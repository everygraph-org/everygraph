// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where the nodes of one leaf go: [`Leaf::place`].
//!
//! - **Twins.** Three or more nodes with the same neighbours in the leaf, linked to each other
//!   or not, are one item, and any other node is one alone. When all the neighbours of an item
//!   are in one other item, it goes around that one; else it is a disc of its own. The nodes of
//!   an item have places in a closed form ([`Slots`]).
//! - **The items** are placed by their links as the children of a region are
//!   ([`place`]), and also by the links of their nodes that leave the leaf. Past [`SOLVED`] items
//!   the leaf is one item instead, so that the room of a thread has a bound.
//! - **In an item** the nodes with links that leave the leaf are outermost, in the order of their
//!   directions; then the item turns toward them.

use std::cmp::Reverse;
use std::ops::Range;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

use everygraph_core::index;
use everygraph_core::rng::mix64;

use super::place::{FREE, Leaving, narrow, place, scratch};
use super::slots::Slots;
use super::turn::{Toward, Turn};

/// The most items of a leaf that are solved: the matrices of a thread then take 4 MiB.
pub(super) const SOLVED: usize = 512;
/// The least twins that are one item. Two make no ring.
const TWINS: usize = 3;
/// A direction of length 1 in [`Links`]. A region adds one for each link of all its nodes, and
/// the sum of 2^42 of them fits 64 bits.
const UNIT: f64 = (1_u64 << 20) as f64;

/// The links of a node of a leaf, as the lists give them. The sums are integers, so that no
/// order of the threads shows in them.
#[derive(Debug, Default)]
pub(super) struct Links {
    /// The sum of the directions of those that leave the leaf, in [`UNIT`]s.
    toward: [AtomicI64; 2],
    /// All of them.
    count: AtomicU64,
}

/// A direction of length 1 as [`Links`] adds it, the opposite one being its negative.
pub(super) fn units(direction: Toward) -> [i64; 2] {
    #[allow(clippy::cast_possible_truncation)]
    direction.map(|a| (a * UNIT) as i64)
}

impl Links {
    /// Adds `count` links, and the sum of the directions of those that leave the leaf.
    pub(super) fn add(&self, toward: [i64; 2], count: u64) {
        for (cell, more) in self.toward.iter().zip(toward) {
            if more != 0 {
                cell.fetch_add(more, Relaxed);
            }
        }
        self.count.fetch_add(count, Relaxed);
    }

    pub(super) fn toward(&self) -> Toward {
        #[allow(clippy::cast_precision_loss)]
        self.toward
            .each_ref()
            .map(|a| a.load(Relaxed) as f64 / UNIT)
    }

    fn all(&self) -> u64 {
        self.count.load(Relaxed)
    }

    /// Whether links that do not cancel out leave the leaf.
    fn leaves(&self) -> bool {
        self.toward.iter().any(|a| a.load(Relaxed) != 0)
    }
}

/// The words of the bits of a node, one bit for each node of its leaf.
fn row(nodes: usize) -> usize {
    nodes.div_ceil(64)
}

fn bits(nodes: usize) -> u64 {
    nodes as u64 * row(nodes) as u64
}

/// The words of 64 bits that hold which nodes of a leaf of `nodes` nodes and `pairs` pairs are
/// neighbours, in the smaller of two forms: for each node a bit for each node, set in the row of
/// either; or how many pairs follow, then each pair as often as the lists have it, at most twice.
pub(super) fn words(nodes: u32, pairs: u64) -> u64 {
    if nodes < 2 || pairs == 0 {
        return 0;
    }
    bits(nodes as usize).min(pairs.saturating_mul(2).saturating_add(1))
}

/// Adds the pair of the nodes `a` and `b` of a leaf of `nodes` nodes, found in the list of `a`,
/// to its [`words`]; false when it has more pairs than its tree says.
pub(super) fn add_pair(words: &[AtomicU64], nodes: usize, a: u32, b: u32) -> bool {
    if words.len() as u64 == bits(nodes) {
        let at = a as usize * row(nodes) + b as usize / 64;
        words[at].fetch_or(1 << (b % 64), Relaxed);
        return true;
    }
    let Some((count, pairs)) = words.split_first() else {
        return false;
    };
    let at = usize::try_from(count.fetch_add(1, Relaxed)).unwrap_or(usize::MAX);
    let pair = u64::from(a.min(b)) << 32 | u64::from(a.max(b));
    let cell = pairs.get(at);
    cell.inspect(|cell| cell.store(pair, Relaxed)).is_some()
}

/// Puts the pairs of a list in order, for [`each_pair`].
fn sort_pairs(words: &mut [u64], nodes: usize) {
    if words.len() as u64 != bits(nodes)
        && let Some((count, pairs)) = words.split_first_mut()
    {
        let count = usize::try_from(*count).unwrap_or(usize::MAX);
        pairs[..count].sort_unstable();
    }
}

/// Calls `f` with each pair of the nodes `a < b` once, in the order of their numbers.
fn each_pair(words: &[u64], nodes: usize, mut f: impl FnMut(usize, usize)) {
    if words.len() as u64 == bits(nodes) {
        let has = |a: usize, b: usize| words[a * row(nodes) + b / 64] >> (b % 64) & 1 == 1;
        for a in 0..nodes {
            for b in a + 1..nodes {
                if has(a, b) || has(b, a) {
                    f(a, b);
                }
            }
        }
    } else if let Some((&count, pairs)) = words.split_first() {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        // No pair is 0: its larger node is not.
        let mut last = 0;
        for &pair in &pairs[..count] {
            if pair != last {
                f(small(pair >> 32), small(pair & u64::from(u32::MAX)));
            }
            last = pair;
        }
    }
}

/// The number of a node of a leaf: a graph has fewer than 2^32.
fn number(i: usize) -> u32 {
    u32::try_from(i).expect("a node of a leaf")
}

/// A node of a leaf from half of a word.
fn small(half: u64) -> usize {
    usize::try_from(half).expect("32 bits")
}

/// A leaf and the room for its work: a value for each of its nodes, and the matrices of a
/// thread.
pub(super) struct Leaf<'a> {
    /// The [`words`] of its pairs.
    pub(super) pairs: &'a mut [u64],
    pub(super) links: &'a [Links],
    /// A hash of the neighbours of each node; then its slot in its item.
    pub(super) hash: &'a mut [u64],
    /// The item of each node; then the slots of an item in another order.
    pub(super) item: &'a mut [u32],
    /// The nodes, those of an item together.
    pub(super) order: &'a mut [u32],
    /// [`scratch`](super::place::scratch) of the items that are solved.
    pub(super) room: &'a mut [f64],
}

/// Some nodes with one place in the order, by the first of them.
#[derive(Clone, Copy, Default)]
struct Group {
    first: u32,
    nodes: u32,
}

impl Group {
    fn range(self) -> Range<usize> {
        let first = self.first as usize;
        first..first + self.nodes as usize
    }
}

/// An item that is solved: twins or one node, and the twins that go around them.
#[derive(Clone, Copy, Default)]
struct Item {
    inner: Group,
    around: Option<Group>,
}

impl Item {
    /// The places of its nodes, whose radius is 1.
    fn slots(self) -> [Option<(Group, Slots)>; 2] {
        let inner = Slots::around(0.0, self.inner.nodes);
        let around = self
            .around
            .map(|of| (of, Slots::around(inner.outer, of.nodes)));
        [Some((self.inner, inner)), around]
    }

    fn radius(self) -> f64 {
        let [inner, around] = self.slots();
        around.or(inner).map_or(1.0, |(_, slots)| slots.outer)
    }
}

/// The angle of a direction, in an order that starts at `(1, 0)`: from 0 to 4 for a whole turn.
/// That of the middle is 0: the sign of `0 / 0` differs by platform, and [`f64::total_cmp`] orders
/// by it.
fn angle([x, y]: Toward) -> f64 {
    let size = x.abs() + y.abs();
    let share = if size > 0.0 { y / size } else { 0.0 };
    match (x < 0.0, y < 0.0) {
        (false, false) => share,
        (false, true) => 4.0 + share,
        (true, _) => 2.0 - share,
    }
}

impl Leaf<'_> {
    /// The nodes of the leaf in its unit disc: calls `put` with each and its centre, and returns
    /// their radius.
    pub(super) fn place(mut self, mut put: impl FnMut(u32, [f32; 2])) -> f32 {
        sort_pairs(self.pairs, self.order.len());
        self.twins();
        let mut groups = [Group::default(); SOLVED];
        let Some(k) = self.groups(&mut groups) else {
            let all = Group {
                first: 0,
                nodes: number(self.order.len()),
            };
            let slots = Slots::around(0.0, all.nodes);
            let scale = 1.0 / slots.outer;
            self.arrange(all, &slots, ([0.0; 2], scale), &mut put);
            return narrow(scale * (1.0 - FREE));
        };
        let mut items = [Item::default(); SOLVED];
        let k = self.items(&groups[..k], &mut items);
        self.solve(&items[..k], &mut put)
    }

    /// Finds the twins: nodes whose neighbours are the same set, or are when each counts among
    /// its own. No node has twins of both kinds. Two sets are the same when the sums of a hash of
    /// their nodes are: two others have one sum with a probability of 2^-64.
    fn twins(&mut self) {
        let of = |i: usize| mix64(i as u64 + 1);
        self.hash.fill(0);
        let hash = &mut *self.hash;
        each_pair(self.pairs, self.order.len(), |a, b| {
            hash[a] = hash[a].wrapping_add(of(b));
            hash[b] = hash[b].wrapping_add(of(a));
        });
        for (i, item) in self.item.iter_mut().enumerate() {
            *item = number(i);
        }
        for own in [false, true] {
            for (i, at) in self.order.iter_mut().enumerate() {
                *at = number(i);
                if own {
                    hash[i] = hash[i].wrapping_add(of(i));
                }
            }
            let of = |i: u32| hash[i as usize];
            self.order.sort_unstable_by_key(|&i| (of(i), i));
            for same in self.order.chunk_by(|&a, &b| of(a) == of(b)) {
                if same.len() >= TWINS {
                    same.iter().for_each(|&i| self.item[i as usize] = same[0]);
                }
            }
        }
    }

    /// Orders the nodes by the group that they are one item in, and numbers the groups by their
    /// smallest node. Returns how many they are; `None` when that is more than are solved.
    fn groups(&mut self, groups: &mut [Group]) -> Option<usize> {
        let item = &mut *self.item;
        self.order.sort_unstable_by_key(|&i| (item[i as usize], i));
        let (mut count, mut first) = (0, 0);
        for same in self
            .order
            .chunk_by(|&a, &b| item[a as usize] == item[b as usize])
        {
            let nodes = number(same.len());
            *groups.get_mut(count)? = Group { first, nodes };
            first += nodes;
            count += 1;
        }
        for (i, of) in groups[..count].iter().enumerate() {
            for &node in &self.order[of.range()] {
                item[node as usize] = number(i);
            }
        }
        Some(count)
    }

    /// The items of the groups, and the strengths of their links into the room, for [`place`]: 1
    /// over the root of the product of the neighbours that a node of each has in the leaf. Returns
    /// how many they are.
    fn items(&mut self, groups: &[Group], items: &mut [Item]) -> usize {
        let k = groups.len();
        let (links, rest) = self.room.split_at_mut(k * k);
        let item = &*self.item;
        each_pair(self.pairs, self.order.len(), |a, b| {
            let (a, b) = (item[a] as usize, item[b] as usize);
            (links[a * k + b], links[b * k + a]) = (1.0, 1.0);
        });
        let set = &*links;
        let linked = |i: usize| (0..k).filter(move |&j| set[i * k + j] > 0.0);
        let degree = &mut rest[..k];
        // The group that a group goes around, and the one that goes around it.
        let (mut inside, mut outside) = ([None; SOLVED], [None::<usize>; SOLVED]);
        for i in 0..k {
            // A group linked to itself is of nodes linked to each other.
            let nodes = linked(i).map(|j| groups[j].nodes - u32::from(i == j));
            degree[i] = f64::from(nodes.sum::<u32>());
            let only = |i: usize| {
                let mut others = linked(i).filter(|&j| j != i);
                others.next().filter(|_| others.next().is_none())
            };
            let larger =
                |a: usize, b: usize| (groups[a].nodes, Reverse(a)) > (groups[b].nodes, Reverse(b));
            // All its neighbours are in one other group. Of two that have only each other the
            // larger goes around, and of more around one group the largest.
            if groups[i].nodes as usize >= TWINS
                && let Some(core) = only(i)
                && (only(core) != Some(i) || larger(i, core))
                && outside[core].is_none_or(|before| larger(i, before))
            {
                if let Some(before) = outside[core].replace(i) {
                    inside[before] = None;
                }
                inside[i] = Some(core);
            }
        }
        // The rows and columns of the items, to the front of the matrix.
        let (mut count, mut at) = (0, 0);
        for i in (0..k).filter(|&i| inside[i].is_none()) {
            items[count] = Item {
                inner: groups[i],
                around: outside[i].map(|around| groups[around]),
            };
            count += 1;
            for j in (0..k).filter(|&j| inside[j].is_none()) {
                let link = if i == j { 0.0 } else { links[i * k + j] };
                links[at] = link / (degree[i] * degree[j]).max(1.0).sqrt();
                at += 1;
            }
        }
        count
    }

    /// Places the items, and in them their nodes; the rest as [`place`](Self::place).
    fn solve(&mut self, items: &[Item], put: &mut impl FnMut(u32, [f32; 2])) -> f32 {
        let k = items.len();
        let mut radius = [1.0; SOLVED];
        for (radius, item) in radius.iter_mut().zip(items) {
            *radius = item.radius();
        }
        let (order, links) = (&*self.order, self.links);
        let leaving = |i: usize| {
            let groups = [Some(items[i].inner), items[i].around];
            let nodes = groups
                .into_iter()
                .flatten()
                .flat_map(|of| &order[of.range()]);
            let mut all = Leaving::default();
            for of in nodes.map(|&node| &links[node as usize]) {
                let [x, y] = of.toward();
                all.toward = [all.toward[0] + x, all.toward[1] + y];
                all.links += of.all() as f64;
            }
            all
        };
        let used = &mut self.room[..index(scratch(k))];
        let placed = place(k, |i| radius[i] * radius[i], Some(&leaving), used);
        // All are scaled by one factor, but the nodes leave some room free.
        let scale = placed.wide(0)[2] / radius[0];
        let mut centres = [[0.0; 2]; SOLVED];
        for (i, centre) in centres[..k].iter_mut().enumerate() {
            let [x, y, _] = placed.wide(i);
            *centre = [x, y];
        }
        for (&item, centre) in items.iter().zip(centres) {
            for (of, slots) in item.slots().into_iter().flatten() {
                self.arrange(of, &slots, (centre, scale / (1.0 - FREE)), put);
            }
        }
        narrow(scale)
    }

    /// Gives the nodes of `group` the places `slots` around `centre`, `scale` times as large. Those
    /// with links that leave the leaf are outermost, where these go and in the order of their
    /// directions; of the others the most linked are in the middle. Then all are turned together.
    fn arrange(
        &mut self,
        group: Group,
        slots: &Slots,
        (centre, scale): ([f64; 2], f64),
        put: &mut impl FnMut(u32, [f32; 2]),
    ) {
        let of = |i: u32| &self.links[i as usize];
        let nodes = &mut self.order[group.range()];
        nodes.sort_unstable_by_key(|&i| (of(i).leaves(), Reverse(of(i).all()), i));
        let still = nodes.partition_point(|&i| !of(i).leaves());
        let leaving = &mut nodes[still..];
        leaving.sort_unstable_by(|&a, &b| {
            let [x, y] = [a, b].map(|i| angle(of(i).toward()));
            x.total_cmp(&y).then(a.cmp(&b))
        });
        // The slots, those of the outermost by their directions.
        let all = &mut self.item[group.range()];
        for (i, slot) in all.iter_mut().enumerate() {
            *slot = number(i);
        }
        let first = (slots.outermost(group.nodes) as usize).min(still);
        let (inner, outer) = all.split_at_mut(first);
        let toward = |slot: u32| angle(slots.place(slot));
        outer.sort_unstable_by(|&a, &b| toward(a).total_cmp(&toward(b)).then(a.cmp(&b)));
        // The slot of each node. A node that leaves takes the next one that is less than half a
        // step before its direction, while as many are left as there are such nodes.
        let slot = &mut self.hash[group.range()];
        let (others, theirs) = slot.split_at_mut(still);
        let mut free = others.iter_mut();
        for (&i, slot) in inner.iter().zip(free.by_ref()) {
            *slot = i.into();
        }
        #[allow(clippy::cast_precision_loss)]
        let half = 2.0 / outer.len() as f64;
        let mut next = 0;
        for (done, slot) in theirs.iter_mut().enumerate() {
            let from = angle(of(leaving[done]).toward()) - half;
            while outer.len() - next > leaving.len() - done && toward(outer[next]) < from {
                free.next()
                    .into_iter()
                    .for_each(|slot| *slot = outer[next].into());
                next += 1;
            }
            *slot = outer[next].into();
            next += 1;
        }
        for (slot, &i) in free.zip(&outer[next..]) {
            *slot = i.into();
        }
        let place = |slot: u64| slots.place(number(small(slot)));
        let both = leaving.iter().zip(&*theirs);
        let turn = Turn::toward(both.map(|(&i, &slot)| (place(slot), of(i).toward())));
        for (&i, &slot) in nodes.iter().zip(&*slot) {
            let [x, y] = turn.of(place(slot));
            put(
                i,
                [centre[0] + scale * x, centre[1] + scale * y].map(narrow),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::Memory;
    use everygraph_core::math::{cos, sin};
    use everygraph_oracle::rng::SplitMix64;

    use super::super::check::faulty;
    use super::*;

    /// The nodes of a leaf with `pairs`, and with the links `leaving` of some of them: their
    /// places and their radius. `more` pairs of the count are not there.
    fn placed(
        nodes: usize,
        pairs: &[(u32, u32)],
        leaving: &[(usize, Toward)],
        more: u64,
    ) -> (Vec<[f32; 2]>, f32) {
        let links: Vec<Links> = (0..nodes).map(|_| Links::default()).collect();
        let len = index(words(number(nodes), pairs.len() as u64 + more));
        let held: Vec<AtomicU64> = (0..len).map(|_| AtomicU64::new(0)).collect();
        // Each pair is in two lists, which are not read one after the other.
        let back = pairs.iter().rev().map(|&(a, b)| (b, a));
        for (a, b) in pairs.iter().copied().chain(back) {
            assert!(add_pair(&held, nodes, a, b));
            links[a as usize].add([0; 2], 1);
        }
        for &(v, toward) in leaving {
            links[v].add(units(toward), 1);
        }
        let mut held: Vec<u64> = held.into_iter().map(AtomicU64::into_inner).collect();
        let leaf = Leaf {
            pairs: &mut held,
            links: &links,
            hash: &mut filled(nodes, 0),
            item: &mut filled(nodes, 0),
            order: &mut filled(nodes, 0),
            room: &mut filled(index(scratch(nodes.min(SOLVED))), 0.0),
        };
        let mut out = filled(nodes, [f32::NAN; 2]);
        let radius = leaf.place(|v, at| out[v as usize] = at);
        let discs = |i: usize| ([out[i][0], out[i][1], radius], 1);
        assert_eq!(faulty(&Memory::unlimited(), nodes, discs).unwrap(), None);
        (out, radius)
    }

    fn filled<T: Clone>(len: usize, value: T) -> Vec<T> {
        std::iter::repeat_n(value, len).collect()
    }

    fn far([a, b]: [f32; 2], [c, d]: [f32; 2]) -> f32 {
        ((a - c) * (a - c) + (b - d) * (b - d)).sqrt()
    }

    /// `n` nodes linked to each other from the number `first` on.
    fn clique(first: u32, n: u32) -> impl Iterator<Item = (u32, u32)> {
        (first..first + n).flat_map(move |a| (first..a).map(move |b| (b, a)))
    }

    /// The two forms of the pairs say the same, however often a list has a pair, and a leaf that
    /// has more pairs than it says is found.
    #[test]
    fn a_leaf_is_the_same_from_bits_and_from_a_list() {
        let mut rng = SplitMix64::new(3);
        let mut forms = [0; 2];
        for nodes in [2_u32, 63, 64, 65, 200] {
            for degree in [1, 2, 40] {
                let mut pairs: Vec<(u32, u32)> = (0..nodes * degree)
                    .map(|_| (rng.below_u32(nodes), rng.below_u32(nodes)))
                    .filter(|(a, b)| a < b)
                    .collect();
                // Ten nodes linked to each other are twins, and only when no pair counts twice.
                pairs.extend(clique(0, 10.min(nodes)).filter(|_| nodes > 64));
                pairs.sort_unstable();
                pairs.dedup();
                let bits = placed(nodes as usize, &pairs, &[], u64::from(nodes).pow(2));
                assert_eq!(
                    placed(nodes as usize, &pairs, &[], 0),
                    bits,
                    "{nodes}, {degree}"
                );
                let len = words(nodes, pairs.len() as u64);
                forms[usize::from(len < super::bits(nodes as usize))] += 1;
            }
        }
        assert!(forms.iter().all(|&n| n > 2), "{forms:?}");
        // The list of one pair of 200 nodes: it has the pair twice, and not a third time.
        let list: [AtomicU64; 3] = Default::default();
        assert_eq!(
            [(200, 1), (200, 0), (1, 0)].map(|(n, m)| words(n, m)),
            [3, 0, 0]
        );
        let found = [(4, 9), (9, 4), (4, 9)].map(|(a, b)| add_pair(&list, 200, a, b));
        assert_eq!(found, [true, true, false]);
        assert!(!add_pair(&[], 200, 0, 1), "a leaf that says it has no pair");
    }

    /// As many links as a graph can have in one direction do not wrap the sum.
    #[test]
    fn the_sum_of_the_directions_has_room_for_every_link() {
        let links = Links::default();
        links.add(units([1.0, -1.0]).map(|a| a << 41), 1 << 41);
        let all = (1_u64 << 41) as f64;
        assert_eq!(links.toward(), [all, -all]);
    }

    /// The middle has a direction in the order, and the others go around from `(1, 0)`.
    #[test]
    fn every_direction_has_a_place_in_the_order() {
        let middle = [[0.0, 0.0], [-0.0, 0.0], [0.0, -0.0], [-0.0, -0.0]];
        assert_eq!(middle.map(angle), [0.0; 4]);
        let right = [[1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [-1.0, 1.0]];
        assert_eq!(right.map(angle), [0.0, 0.5, 1.0, 1.5]);
        let left = right.map(|at| at.map(|a| -a));
        assert_eq!(left.map(angle), [2.0, 2.5, 3.0, 3.5]);
    }

    /// Twins that have one neighbour, or one group of them, are around it, and the group is in
    /// the middle: a star, hubs that share all their neighbours, and a clique whose nodes but
    /// one have only each other.
    #[test]
    fn twins_go_around_what_they_are_linked_to() {
        for (hubs, leaves) in [(1, 3), (1, 60), (2, 40), (3, 200), (5, 600)] {
            let pairs: Vec<_> = (0..hubs)
                .flat_map(|h| (0..leaves).map(move |v| (h, hubs + v)))
                .collect();
            let (at, _) = placed((hubs + leaves) as usize, &pairs, &[], 0);
            let from: Vec<f32> = at.iter().map(|&p| far(p, [0.0; 2])).collect();
            let (inner, outer) = from.split_at(hubs as usize);
            let most = inner.iter().copied().fold(0.0, f32::max);
            // Two hubs are two items, and nothing is around the two.
            if hubs != 2 {
                assert!(outer.iter().all(|&r| r > most), "{hubs} and {leaves}");
                let middle: f32 = [0, 1]
                    .map(|i| {
                        at.iter()
                            .take(hubs as usize)
                            .map(|p| p[i])
                            .sum::<f32>()
                            .abs()
                    })
                    .iter()
                    .sum();
                assert!(middle < 1e-5, "{hubs} and {leaves}: {middle}");
            }
        }
        // A clique of 13: its first node has a link more, to a path.
        let pairs: Vec<_> = clique(0, 13).chain([(0, 13), (13, 14)]).collect();
        let (at, radius) = placed(15, &pairs, &[], 0);
        let around: Vec<f32> = (1..13).map(|v| far(at[v], at[0])).collect();
        let [least, most] = [f32::min, f32::max].map(|f| around.iter().copied().reduce(f).unwrap());
        assert!(
            most < 5.0 * radius && least > 2.0 * radius,
            "{around:?}, {radius}"
        );
        // Two of more groups around one node: the largest goes around it, the other beside.
        let split = (1..5).map(|v| (0, v)).chain((5..12).map(|v| (0, v)));
        let pairs: Vec<_> = split.chain(clique(1, 4)).collect();
        let (at, radius) = placed(12, &pairs, &[], 0);
        assert!((5..12).all(|v| far(at[v], at[0]) < 3.0 * radius), "{at:?}");
        assert!((1..5).all(|v| far(at[v], at[0]) > 3.0 * radius), "{at:?}");
    }

    /// The nodes of an item with links that leave the leaf are outermost and each where its own
    /// go, whether these go all around, to two sides or all to one.
    #[test]
    fn links_that_leave_an_item_go_straight_out() {
        for nodes in [30_usize, 90, 1_000] {
            for (leaving, turn) in [(1, 1.0), (2, 1.0), (5, 1.0), (12, 1.0), (6, 0.0)] {
                let to = |i: usize| {
                    let angle = 0.3 + std::f64::consts::TAU * turn * i as f64 / leaving as f64;
                    [cos(angle), sin(angle)]
                };
                // Nodes without pairs are one item. Those that leave are every 7th, from the last.
                let node = |i: usize| nodes - 1 - 7 * (i * 7 % leaving) % nodes;
                let out: Vec<_> = (0..leaving).map(|i| (node(i), to(i))).collect();
                let (at, radius) = placed(nodes, &[], &out, 0);
                let what = format!("{leaving} of {nodes}, {turn}");
                let from = |v: usize| far(at[v], [0.0; 2]);
                let least = out.iter().map(|&(v, _)| from(v)).reduce(f32::min).unwrap();
                let still = (0..nodes).filter(|v| out.iter().all(|(o, _)| o != v));
                assert!(still.map(from).all(|r| r <= least + 1.1 * radius), "{what}");
                // Those that all go to one side have places on both sides of it.
                let most = if turn > 0.0 { 0.8 } else { 0.4 };
                for (v, [a, b]) in out {
                    let [x, y] = at[v].map(f64::from);
                    let along = (x * a + y * b) / (x * x + y * y).sqrt();
                    assert!(along > most, "{what}: {along}");
                }
            }
        }
    }

    /// Nodes whose links go where slots are have these slots, the first and the last of the ring
    /// among them.
    #[test]
    fn a_node_has_the_slot_that_its_links_go_to() {
        for nodes in [12_u32, 40, 90] {
            let slots = Slots::around(0.0, nodes);
            let mut ring: Vec<_> = (slots.outermost(nodes)..nodes)
                .map(|i| slots.place(i))
                .collect();
            ring.sort_unstable_by(|&a, &b| angle(a).total_cmp(&angle(b)));
            let to = [0, 1, ring.len() / 2, ring.len() - 1].map(|i| ring[i]);
            let out: Vec<_> = to
                .iter()
                .map(|&[x, y]| {
                    let len = (x * x + y * y).sqrt();
                    [x / len, y / len]
                })
                .enumerate()
                .collect();
            let (at, _) = placed(nodes as usize, &[], &out, 0);
            for (v, [a, b]) in out {
                let [x, y] = at[v].map(f64::from);
                let along = (x * a + y * b) / (x * x + y * y).sqrt();
                assert!(along > 1.0 - 1e-6, "{v} of {nodes}: {along}");
            }
        }
    }

    /// Past the most items that are solved a leaf is one spiral: the most linked in the middle.
    #[test]
    fn a_leaf_of_too_many_items_is_one_spiral() {
        let path = |n: u32| (1..n).map(|v| (v - 1, v));
        let solved = placed(512, &path(512).collect::<Vec<_>>(), &[], 0).0;
        let near = |at: &[[f32; 2]]| {
            let steps = at.windows(2).map(|p| far(p[0], p[1]));
            steps.sum::<f32>() / at.len() as f32
        };
        // 513 nodes, and node 300 linked to 5 of them.
        let hub = (0..5).map(|i| (300, 400 + 2 * i));
        let spiral = placed(513, &path(513).chain(hub).collect::<Vec<_>>(), &[], 0).0;
        assert!(
            near(&spiral) > 5.0 * near(&solved),
            "a spiral has no order of a path"
        );
        assert_eq!(spiral[300], [0.0; 2]);
    }
}
