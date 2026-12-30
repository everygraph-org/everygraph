// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where the children of one region go: [`place`] puts discs of given areas into the unit
//! disc, those with strong links near each other.
//!
//! 1. **Target distances.** Two linked children want to touch, and a weaker link leaves a
//!    longer gap; two others want the length of the shortest path of links between them. Those
//!    without a link want to touch each other, and to be far from the rest: so they are one group.
//! 2. **Stress.** From a start by classical scaling (the two largest eigenvectors of the
//!    centred squared distances), each child in turn moves to where the stress
//!    `Σ (|p_i − p_j| − d_ij)² / d_ij²` of its own terms is lower: localized stress
//!    majorization (Gansner, Koren and North 2004), the solver of Graphviz's `neato`.
//! 3. **Links that leave** the group, for the nodes of a leaf: after two thirds of the sweeps the
//!    group is turned toward them, and in the last third each child is also drawn to the edge of
//!    the group, where its own go. The group is turned again at the end.
//! 4. **Packing.** The group is scaled up until its discs have room, what still overlaps is
//!    pushed apart, the discs are drawn together a little, a few times, and all is scaled into
//!    the disc. Drawing them together further fills the map more and loses which are near
//!    (ADR 0017).
//!
//! The radii are never changed one by one: all are scaled by one factor, so the areas of
//! siblings are as their nodes. Nothing here is random, and the result
//! depends on the arguments alone: not on the region's number, the rest of the tree or
//! the thread.

use everygraph_core::math::{cos, ln, sin, sum};

use super::turn::{Toward, Turn};

/// Between two discs, and between a disc and its parent's edge, a share of their radii
/// stays free. It is also far more than the rounding to `f32` can take, so that a stored
/// layout keeps its rules.
pub(super) const FREE: f64 = 1.0 / 64.0;
/// The gap that two children with the strongest link want, in mean radii.
const GAP: f64 = 0.15;
/// The gap between two children without a path of links, as a share of the farthest pair with
/// one. Half would put one of them at the edge of the group of the other.
const APART: f64 = 0.7;
/// Steps of the power iteration of each eigenvector.
const POWER_STEPS: u32 = 50;
/// Sweeps of the stress solver, and the last of them that see the links that leave.
const STRESS_SWEEPS: u32 = 30;
const PULL_SWEEPS: u32 = 10;
/// The weight of the pull of the links that leave, as a share of a child's stress weights.
const PULL: f64 = 0.1;
/// The square of the least radius around the discs before they are pushed apart, whose own
/// squares add up to 1: they cover at most half of it. Discs that start on top of each other
/// throw each other out of their places.
const ROOM: f64 = 2.0;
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

/// The vectors of [`Room`], beside its two matrices.
const VECTORS: usize = 6;

/// The numbers that [`place`] works in for `k` children, `u64::MAX` when they are more.
pub(super) const fn scratch(k: usize) -> u64 {
    let k = k as u64;
    k.saturating_mul(k.saturating_mul(2).saturating_add(VECTORS as u64))
}

/// The places of `k` children in the unit disc.
pub(super) struct Placed<'a> {
    x: &'a [f64],
    y: &'a [f64],
    r: &'a [f64],
}

/// The links of a child that leave the group.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Leaving {
    /// Where they go.
    pub(super) toward: Toward,
    /// How many links the child has, those in the group included.
    pub(super) links: f64,
}

impl Placed<'_> {
    /// The centre and the radius of child `i`, before they are rounded.
    pub(super) fn wide(&self, i: usize) -> [f64; 3] {
        [self.x[i], self.y[i], self.r[i]]
    }
}

/// `x` as the layout stores it. The callers of [`place`] give it areas and links above 0
/// alone, so it is finite; [`store`](super::store) refuses one that is not.
#[allow(clippy::cast_possible_truncation)]
pub(super) fn narrow(x: f64) -> f32 {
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
    /// The edge of the group that each child is drawn to, as a vector of length 1, times the
    /// weight of the pull.
    pull: [&'a mut [f64]; 2],
}

/// Places `k ≥ 1` children of the areas `size` in the unit disc. The first `k²` numbers of
/// `room` hold the strength of the link between each pair, both ways: 0 for none, and
/// comparable with each other. `room` has [`scratch`]`(k)` numbers, and any may be left in it.
/// `leaving` says what is known of the links of each child that leave the group.
pub(super) fn place<'a>(
    k: usize,
    size: impl Fn(usize) -> f64,
    leaving: Option<&dyn Fn(usize) -> Leaving>,
    room: &'a mut [f64],
) -> Placed<'a> {
    let mut s = Room::of(k, size, room);
    s.distances();
    if !s.scaling() {
        s.spiral();
    }
    if let Some(leaving) = leaving {
        s.stress(STRESS_SWEEPS - PULL_SWEEPS, None);
        s.centre();
        s.turn(leaving);
        let edge = s.edge(leaving);
        s.stress(PULL_SWEEPS, Some(edge));
        s.pack();
        // The pull and the packing moved what the first turn saw.
        s.turn(leaving);
    } else {
        s.stress(STRESS_SWEEPS, None);
        s.pack();
    }
    Placed {
        x: s.x,
        y: s.y,
        r: s.r,
    }
}

impl<'a> Room<'a> {
    /// That of `k` children of the areas `size`: 1 in all.
    fn of(k: usize, size: impl Fn(usize) -> f64, room: &'a mut [f64]) -> Self {
        let (d, rest) = room.split_at_mut(k * k);
        let (b, rest) = rest.split_at_mut(k * k);
        let mut parts = rest.chunks_exact_mut(k);
        let mut part = || parts.next().expect("room for every vector");
        let s = Self {
            k,
            d,
            b,
            x: part(),
            y: part(),
            r: part(),
            next: part(),
            pull: [part(), part()],
        };
        let total = sum((0..k).map(&size));
        for (i, r) in s.r.iter_mut().enumerate() {
            *r = (size(i) / total).sqrt();
        }
        s
    }

    /// Turns the links into the target distances.
    fn distances(&mut self) {
        let k = self.k;
        let strongest = self.d.iter().copied().fold(0.0, f64::max);
        #[allow(clippy::cast_precision_loss)]
        let gap = GAP * sum(self.r.iter().copied()) / k as f64;
        for i in 0..k {
            self.next[i] = sum(self.d[i * k..(i + 1) * k].iter().copied());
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
        let finite = self.d.iter().copied().filter(|x| x.is_finite());
        let far = finite.fold(0.0, f64::max);
        for i in 0..k {
            for j in 0..k {
                if self.d[i * k + j].is_infinite() {
                    let linked = self.next[i] > 0.0 || self.next[j] > 0.0;
                    let free = if linked { APART * far } else { gap };
                    self.d[i * k + j] = free + self.r[i] + self.r[j];
                }
            }
        }
    }

    /// All children on a spiral of even density, the first in the middle.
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

    /// Turns the group around the origin toward the links that leave it.
    fn turn(&mut self, leaving: &dyn Fn(usize) -> Leaving) {
        let members = (0..self.k).map(|i| ([self.x[i], self.y[i]], leaving(i).toward));
        let turn = Turn::toward(members);
        for (x, y) in self.x.iter_mut().zip(&mut *self.y) {
            [*x, *y] = turn.of([*x, *y]);
        }
    }

    /// Sets the pull of each child: the mean direction of its links that leave, whose length
    /// says how much they agree, times the share of its links that they are, which together are
    /// the sum of the directions over all its links. Returns the radius of the group.
    fn edge(&mut self, leaving: &dyn Fn(usize) -> Leaving) -> f64 {
        let mut edge = 0.0_f64;
        for i in 0..self.k {
            let Leaving { toward, links } = leaving(i);
            let by = if links > 0.0 { PULL / links } else { 0.0 };
            (self.pull[0][i], self.pull[1][i]) = (by * toward[0], by * toward[1]);
            let (x, y) = (self.x[i], self.y[i]);
            edge = edge.max((x * x + y * y).sqrt() + self.r[i]);
        }
        edge
    }

    /// `sweeps` over the children. With the radius `edge` of the group, each is also drawn to the
    /// edge where its links that leave go.
    fn stress(&mut self, sweeps: u32, edge: Option<f64>) {
        let k = self.k;
        for _ in 0..sweeps {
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
                if let Some(edge) = edge {
                    let (ax, ay) = (self.pull[0][i], self.pull[1][i]);
                    // The weight is as long as the pull, so the two make the vector itself.
                    px += weights * edge * ax;
                    py += weights * edge * ay;
                    weights += weights * (ax * ax + ay * ay).sqrt();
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

    /// Scales the group up until some disc reaches the radius at which all have [`ROOM`].
    fn room(&mut self) {
        self.centre();
        let mut by = f64::INFINITY;
        for i in 0..self.k {
            let len = (self.x[i] * self.x[i] + self.y[i] * self.y[i]).sqrt();
            by = by.min((ROOM.sqrt() - self.r[i]) / len);
        }
        if by > 1.0 && by.is_finite() {
            self.x.iter_mut().for_each(|a| *a *= by);
            self.y.iter_mut().for_each(|a| *a *= by);
        }
    }

    /// Packs the discs, and scales them into the unit disc.
    fn pack(&mut self) {
        self.room();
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
            let (mut far, mut at) = (0.0, (0.0, 0.0));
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
                near = near.min((dx * dx + dy * dy).sqrt() / (self.r[i] + self.r[j]));
            }
        }
        // One child has no other: its own radius is the bound.
        let near = if near.is_finite() { near } else { 1.0 };
        let mut around = 0.0_f64;
        for i in 0..self.k {
            let len = (self.x[i] * self.x[i] + self.y[i] * self.y[i]).sqrt();
            around = around.max(len + near * self.r[i]);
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
    use super::{Leaving, PULL, Room, narrow, place, scratch};

    #[test]
    fn the_room_of_any_width_is_counted_in_64_bits() {
        assert_eq!([0, 1, 64].map(scratch), [0, 8, 8576]);
        assert_eq!(scratch(1 << 16), (1 << 33) + 6 * (1 << 16));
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
            let mut room = [0.0; 8576];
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
            let placed = place(k, |i| f64::from(sizes[i]), None, room);
            let found = faulty(&Memory::unlimited(), k, |i| {
                (placed.wide(i).map(narrow), sizes[i])
            });
            assert_eq!(found.unwrap(), None, "case {case}: {sizes:?}");
        }
    }

    /// Two children at one point are pushed to opposite sides, each pair in its own direction.
    #[test]
    fn children_at_one_point_go_opposite_ways() {
        let mut room: Vec<f64> = (0..scratch(3)).map(|_| 0.0).collect();
        let s = Room::of(3, |_| 1.0, &mut room);
        let ways = [(0, 1), (0, 2), (1, 2)].map(|(i, j)| {
            let ((a, b, len), (c, d, _)) = (s.apart(i, j), s.apart(j, i));
            assert_eq!((len, a, b), (0.0, -c, -d));
            assert!((a * a + b * b - 1.0).abs() < 1e-12);
            (a, b)
        });
        assert!(ways[0] != ways[1] && ways[1] != ways[2] && ways[0] != ways[2]);
    }

    /// A child is drawn to the edge by the share of its links that leave: one without a link is
    /// not, and stays a number.
    #[test]
    fn a_child_without_a_link_is_not_drawn_to_the_edge() {
        let mut room: Vec<f64> = (0..scratch(3)).map(|_| 0.0).collect();
        let mut s = Room::of(3, |_| 1.0, &mut room);
        s.edge(&|i| Leaving {
            toward: [[0.0, 0.0], [3.0, 0.0], [0.0, -4.0]][i],
            links: [0.0, 3.0, 8.0][i],
        });
        assert_eq!(s.pull[0], [0.0, PULL, 0.0]);
        assert_eq!(s.pull[1], [0.0, 0.0, -PULL / 2.0]);
    }

    /// The larger the share of its links that leave, the nearer to the edge a child goes.
    #[test]
    fn a_child_goes_toward_its_links_that_leave() {
        // A grid of 7 by 7, and the child in its middle.
        let (side, middle) = (7, 24);
        let k = side * side;
        let out = |share: f64| {
            let mut room: Vec<f64> = (0..scratch(k)).map(|_| 0.0).collect();
            for i in 0..k {
                for j in [i + 1, i + side] {
                    if j < k && (j == i + side || j % side > 0) {
                        (room[i * k + j], room[j * k + i]) = (1.0, 1.0);
                    }
                }
            }
            let leaving = |i: usize| Leaving {
                toward: [if i == middle { 4.0 * share } else { 0.0 }, 0.0],
                links: 4.0,
            };
            let placed = place(k, |_| 1.0, Some(&leaving), &mut room);
            placed.wide(middle)[0]
        };
        let far = [1e-6, 0.3, 1.0].map(out);
        assert!(far[0] < far[1] && far[1] < far[2], "{far:?}");
    }

    /// Children without a link to another are one group, apart from those with links; and when
    /// none has a link, all are.
    #[test]
    fn children_without_a_link_are_one_group() {
        for (linked, alone) in [(20, 20), (40, 5), (3, 60), (0, 64)] {
            let k = linked + alone;
            let mut room: Vec<f64> = (0..scratch(k)).map(|_| 0.0).collect();
            for i in 1..linked {
                (room[(i - 1) * k + i], room[i * k + i - 1]) = (1.0, 1.0);
            }
            let placed = place(k, |i| 1.0 + i as f64 / k as f64, None, &mut room);
            let discs: Vec<[f64; 3]> = (0..k).map(|i| placed.wide(i)).collect();
            let group = &discs[linked..];
            let middle = [0, 1].map(|a| group.iter().map(|d| d[a]).sum::<f64>() / alone as f64);
            let length = |x: f64, y: f64| (x * x + y * y).sqrt();
            let from = |d: &[f64; 3]| length(d[0] - middle[0], d[1] - middle[1]);
            let edge = group.iter().map(|d| from(d) + d[2]).fold(0.0, f64::max);
            assert!(
                discs[..linked].iter().all(|d| from(d) > edge),
                "{linked}, {alone}"
            );
            let full = group.iter().map(|d| d[2] * d[2]).sum::<f64>() / (edge * edge);
            assert!(full > 0.4, "{linked}, {alone}: {full}");
        }
    }
}
