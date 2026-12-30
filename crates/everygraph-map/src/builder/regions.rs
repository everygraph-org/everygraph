// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The arrays of the regions (§ 5.3): the region table, the amounts of every measure in each
//! region and between siblings, and the main members.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_community::map::StoredMap;
use everygraph_community::map::measure::{self, Counted};
use everygraph_core::{ByteSink, ByteSource, Memory, NodeArray, SegVec, index, par, widen};
use everygraph_format::container::{Container, StoredResult, Value};
use everygraph_kernels::edge_map::Source;

use super::amounts::Kind;
use super::frame::{Regions, id};
use super::links::{Degrees, VALUES, chunk};
use super::{BuildError, Request, invalid};
use crate::array::{array, whole, whole_mut};
use crate::egmap::geometry::Disc;
use crate::egmap::hues::{COLOURED, Top, colour, hues};
use crate::egmap::members::{MOST, Member, NONE, Standing};
use crate::egmap::{Element, Ends, Level, MapWriter, RegionKind, Values, Wide};

/// Ranks fit 16 bits: a parent of more children has no matrix (§ 5.3).
const MAX_RANKS: usize = 65_535;
/// Entries of the sibling graph that a reader decodes at once, about, and lists of a call.
pub(super) const SIBLING_BATCH: usize = 4096;
const LISTS: u32 = 64;
/// Leaves of which a task finds the main members.
const LEAVES: NonZeroUsize = NonZeroUsize::new(256).expect("not zero");

/// Writes the array `name` of the `count` values `of(0), of(1), …`.
pub(super) fn column<K: ByteSink, T>(
    writer: &mut MapWriter<K>,
    name: &str,
    count: usize,
    of: impl Fn(usize) -> T,
) -> Result<(), BuildError>
where
    for<'v> Values<'v>: From<&'v [T]>,
{
    let element = Values::from(&[][..] as &[T]).element();
    writer.begin_array(name, element, chunk(element))?;
    for from in (0..count).step_by(VALUES) {
        let some: Vec<T> = (from..count.min(from + VALUES)).map(&of).collect();
        writer.write_values(Values::from(&some[..]))?;
    }
    Ok(writer.end_array()?)
}

impl Regions {
    /// The colour of each region (§ 3.2).
    pub(super) fn colours(
        &self,
        discs: &NodeArray<Disc>,
        memory: &Memory,
    ) -> Result<NodeArray<u8>, BuildError> {
        let tops = self.children(0).take(COLOURED).map(|g| Top {
            disc: discs[g],
            nodes: self.nodes[g].into(),
            neutral: self.kind[g].is_left_over(),
        });
        let hues = hues(&tops.collect::<Vec<_>>());
        let mut colours = array(memory, "map colours", self.count(), |_| 0_u8)?;
        for g in 0..self.count() {
            let parent = self.parent[g];
            colours[g] = colour(g, self.kind[g], parent, colours[parent as usize], &hues);
        }
        Ok(colours)
    }

    /// The levels of `tree` from the top: the modularity of each, whose partition is the regions
    /// of its depth and the leaves above them.
    pub(super) fn levels<S: ByteSource>(
        &self,
        tree: &StoredMap<'_, S>,
        memory: &Memory,
    ) -> Result<Vec<Level>, BuildError> {
        let table = tree.table(memory)?;
        let deepest = self.depth.iter().copied().max().unwrap_or(0);
        let all = table.volume[0] as f64;
        let level = |depth: u8| {
            let (mut inside, mut squares) = (0_u64, 0_u128);
            for g in 0..self.count() {
                let own = self.depth[g];
                if own == depth || (own < depth && self.children(g).is_empty()) {
                    let volume = u128::from(table.volume[g]);
                    inside += table.internal[g];
                    squares += volume * volume;
                }
            }
            let modularity = 2.0 * inside as f64 / all - squares as f64 / (all * all);
            Level {
                modularity: Some(if all > 0.0 { modularity } else { 0.0 }),
                baseline: None,
                // Nothing computes it yet (#456).
                weak: None,
            }
        };
        Ok((1..=deepest).map(level).collect())
    }

    /// Writes the region table but for the partners and the main members.
    pub(super) fn write<K: ByteSink>(
        &self,
        writer: &mut MapWriter<K>,
        discs: &NodeArray<Disc>,
    ) -> Result<(), BuildError> {
        let count = self.count();
        // The root is its own in the map tree too.
        column(writer, "regions.parent", count, |g| self.parent[g])?;
        column(writer, "regions.kind", count, |g| self.kind[g].code())?;
        column(writer, "regions.nodes", count, |g| u64::from(self.nodes[g]))?;
        column(writer, "regions.merged", count, |g| self.merged[g])?;
        column(writer, "regions.disc", 3 * count, |i| {
            let (x, y, r) = discs[i / 3];
            [x, y, r][i % 3]
        })?;
        if self.nodes[0] > 0 {
            column(writer, "regions.first", count, |g| u64::from(self.first[g]))?;
        }
        Ok(())
    }

    /// Writes `regions.main` (§ 5.3), and gives the map positions of the main members.
    pub(super) fn main_members<K: ByteSink>(
        &self,
        order: &NodeArray<u32>,
        degrees: &Degrees,
        memory: &Memory,
        writer: &mut MapWriter<K>,
    ) -> Result<NodeArray<[u32; MOST]>, BuildError> {
        let mut main = array(memory, "map main members", self.count(), |_| [NONE; MOST])?;
        let own = |leaf: usize| {
            let g = self.leaves[leaf];
            let mut standing = Standing::default();
            for p in self.positions(g as usize) {
                standing.add(Member {
                    degree: degrees.degree(p),
                    id: order[p],
                    position: id(p),
                });
            }
            (g, standing)
        };
        let mut close = |g: usize, nodes: &Standing| {
            // No name stands for regions of several, or for nodes without a group.
            if !matches!(
                self.kind[g],
                RegionKind::Aggregate | RegionKind::Other | RegionKind::Ungrouped
            ) {
                main[g] = nodes.main();
            }
        };
        let mut shut = |g: usize, nodes: Standing, around: Option<&mut Standing>| {
            close(g, &nodes);
            if let Some(around) = around {
                around.join(&nodes);
            }
        };
        let mut walk = Walk::new(self);
        const BATCH: usize = 1 << 14;
        for from in (0..self.leaves.len()).step_by(BATCH) {
            let some = BATCH.min(self.leaves.len() - from);
            let made = par::map_ranges(some, LEAVES, |r| {
                (from + r.start..from + r.end).map(own).collect::<Vec<_>>()
            });
            for (leaf, nodes) in made.into_iter().flatten() {
                *walk.enter(leaf as usize, Standing::default, &mut shut) = nodes;
            }
        }
        walk.end(&mut shut);
        column(writer, "regions.main", MOST * self.count(), |i| {
            main[i / MOST][i % MOST]
        })?;
        Ok(main)
    }
}

/// A walk over the leaves in map order that adds something up: it keeps what it has of the regions
/// that are open, each in the one before. The walk is over at [`end`](Self::end).
pub(super) struct Walk<'a, T> {
    regions: &'a Regions,
    open: Vec<(u32, T)>,
}

impl<'a, T> Walk<'a, T> {
    pub(super) fn new(regions: &'a Regions) -> Self {
        Self {
            regions,
            open: Vec::new(),
        }
    }

    /// What there is of `leaf`, the last one entered or the next, and `none` when it is new. A
    /// region whose last leaf is before it goes to `shut`, with what there is of the one around.
    pub(super) fn enter(
        &mut self,
        leaf: usize,
        none: impl Fn() -> T,
        shut: &mut impl FnMut(usize, T, Option<&mut T>),
    ) -> &mut T {
        let first = self.regions.positions(leaf).start;
        while let Some(&(g, _)) = self.open.last() {
            if self.regions.positions(g as usize).contains(&first) {
                break;
            }
            self.shut(shut);
        }
        let deepest = self.open.last().map(|o| o.0);
        let from = self.open.len();
        let mut g = id(leaf);
        while Some(g) != deepest {
            self.open.push((g, none()));
            if g == 0 {
                break;
            }
            g = self.regions.parent[g as usize];
        }
        self.open[from..].reverse();
        let last = self.open.len() - 1;
        &mut self.open[last].1
    }

    fn shut(&mut self, shut: &mut impl FnMut(usize, T, Option<&mut T>)) {
        if let Some((g, own)) = self.open.pop() {
            shut(g as usize, own, self.open.last_mut().map(|o| &mut o.1));
        }
    }

    /// Every region that is still open goes to `shut`.
    pub(super) fn end(mut self, shut: &mut impl FnMut(usize, T, Option<&mut T>)) {
        while !self.open.is_empty() {
            self.shut(shut);
        }
    }
}

/// A measure that is stored for the map tree of a request (`docs/spec/eg-communities.md` § 7).
pub(super) struct StoredMeasure<'f, S> {
    file: &'f Container<S>,
    root: StoredResult<'f, S>,
    regions: u64,
    /// The pairs of siblings that have an amount.
    pairs: u64,
    /// Its parts: those of the regions, then those of the pairs.
    parts: [&'static [&'static str]; 2],
}

impl<'f, S: ByteSource> StoredMeasure<'f, S> {
    /// That of `counted`; `None` when it is not stored.
    pub(super) fn find(
        request: &Request<'f, S>,
        counted: &Counted,
    ) -> Result<Option<Self>, BuildError> {
        let file = request.file;
        let key = measure::key(request.tree.graph(), request.tree, counted)?;
        let Some(root) = file.find_result(&key)? else {
            return Ok(None);
        };
        if root.len() < 3 {
            return Err(invalid("a stored measure without its counts"));
        }
        let mut head = [0; 3];
        root.read(0, &mut head)?;
        let [regions, pairs, directed] = head;
        let parts: [&[&str]; 2] = if directed == 1 {
            [&["internal", "out", "in"], &["matrix.out", "matrix.in"]]
        } else {
            [&["internal", "external"], &["matrix"]]
        };
        Ok(Some(Self {
            file,
            root,
            regions,
            pairs,
            parts,
        }))
    }

    /// That of `counted`, which must be there.
    pub(super) fn open(request: &Request<'f, S>, counted: &Counted) -> Result<Self, BuildError> {
        Self::find(request, counted)?
            .ok_or_else(|| invalid(format!("no measure of the {counted} is stored")))
    }

    /// Its part `name`, of `count` amounts of `words` words.
    fn stored(
        &self,
        name: &str,
        (count, words): (u64, usize),
    ) -> Result<StoredResult<'f, S>, BuildError> {
        let part = self.file.result_part(&self.root, name)?;
        let part = part.filter(|p| p.value_type() == u64::TYPE);
        let part = part.filter(|p| Some(p.len()) == count.checked_mul(widen(words)));
        part.ok_or_else(|| invalid("a stored measure of another map tree or column"))
    }

    /// The amounts of its part `name`, `count` of `words` words, to read forwards.
    fn part(
        &self,
        name: &str,
        (count, words): (u64, usize),
        memory: &Memory,
    ) -> Result<Column<'f, S>, BuildError> {
        Ok(Column {
            part: self.stored(name, (count, words))?,
            words,
            read: 0,
            piece: SegVec::new(memory, "map measures"),
            used: 0,
        })
    }

    /// Calls `f` with what joins each region to the others, by id, of a measure whose amounts
    /// have one word.
    pub(super) fn outside(&self, f: &mut dyn FnMut(u64)) -> Result<(), BuildError> {
        const PIECE: usize = 1024;
        let parts = self.parts[0][1..].iter();
        let parts = parts.map(|name| self.stored(name, (self.regions, 1)));
        let parts = parts.collect::<Result<Vec<_>, _>>()?;
        for from in (0..self.regions).step_by(PIECE) {
            let len = usize::try_from(self.regions - from).map_or(PIECE, |l| l.min(PIECE));
            let (mut sums, mut room) = ([0_u64; PIECE], [0; PIECE]);
            for part in &parts {
                part.read(from, &mut room[..len])?;
                let sums = sums.iter_mut().zip(&room);
                sums.for_each(|(sum, x)| *sum = sum.saturating_add(*x));
            }
            sums[..len].iter().for_each(|&sum| f(sum));
        }
        Ok(())
    }

    /// The parts of the pairs, in the order of `matrix.pairs`: of a directed graph those from
    /// the first of a pair, then those to it.
    fn of_pairs(&self, kind: &Kind, memory: &Memory) -> Result<Vec<Column<'f, S>>, BuildError> {
        let of = |name: &&str| self.part(name, (self.pairs, kind.words()), memory);
        self.parts[1].iter().map(of).collect()
    }

    /// The first word of what it adds up inside the root: the whole graph.
    pub(super) fn total(&self) -> Result<u64, BuildError> {
        let part = self.file.result_part(&self.root, "internal")?;
        let part = part.filter(|p| !p.is_empty() && p.value_type() == u64::TYPE);
        let mut first = [0];
        part.ok_or_else(|| invalid("a stored measure without its parts"))?
            .read(0, &mut first)?;
        Ok(first[0])
    }
}

/// The amounts of a part of a stored measure, read forwards, a piece at a time.
struct Column<'f, S> {
    part: StoredResult<'f, S>,
    /// The words of an amount.
    words: usize,
    /// The words read so far, the last of them, and how many of these are used.
    read: u64,
    piece: SegVec<u64>,
    used: usize,
}

impl<S: ByteSource> Column<'_, S> {
    /// The next words: [`VALUES`] of them, or those that are left.
    fn piece(&mut self) -> Result<&[u64], BuildError> {
        let left = self.part.len() - self.read;
        let len = usize::try_from(left).map_or(VALUES, |left| left.min(VALUES));
        self.piece.try_resize(len, 0)?;
        let piece = self.piece.as_mut_slice().unwrap_or_default();
        self.part.read(self.read, piece)?;
        self.read += widen(len);
        self.used = len;
        Ok(piece)
    }

    /// The next amount.
    fn next(&mut self, kind: &Kind) -> Result<Wide, BuildError> {
        if self.used == self.piece.len() {
            self.piece()?;
            self.used = 0;
        }
        let words = self.piece.as_slice().unwrap_or_default();
        let words = words.get(self.used..self.used + self.words);
        self.used += self.words;
        let words = words.ok_or_else(|| invalid("a stored measure of another map tree"))?;
        Ok(kind.amount(words))
    }
}

/// The pairs of the matrix (§ 5.3), found in one pass over the sibling graph.
pub(super) struct Matrix {
    /// The pairs of siblings of the map tree, in its order.
    pairs: u64,
    /// Those of parents with too many children, which the matrix has not: a range for each such
    /// parent at most, since the pairs of its children follow one another.
    without: Vec<Range<u64>>,
}

/// Writes `matrix.pairs`, `matrix.offsets` and `regions.partner`, from the sibling graph and
/// the main measure.
pub(super) fn matrix<S: ByteSource + Sync, K: ByteSink>(
    tree: &StoredMap<'_, S>,
    regions: &Regions,
    (main, stored): (&Kind, &StoredMeasure<'_, S>),
    window: usize,
    memory: &Memory,
    writer: &mut MapWriter<K>,
) -> Result<Matrix, BuildError> {
    let count = regions.count();
    let mut offsets = array(memory, "map matrix", count + 1, |_| 0_u64)?;
    let mut partner = array(memory, "map partners", count, |_| 0_u32)?;
    let mut amounts = stored.of_pairs(main, memory)?;
    let mut all = Matrix {
        pairs: 0,
        without: Vec::new(),
    };
    let with_rows = regions.nodes[0] > 0;
    if with_rows {
        writer.begin_array("matrix.pairs", Element::U32, chunk(Element::U32))?;
    }
    // The most that joins each child of the parent `of` to a sibling.
    let mut of = 0;
    let mut best: SegVec<[Wide; 2]> = SegVec::new(memory, "map partners");
    let mut row = |a: u32, list: &[u32]| -> Result<(), BuildError> {
        let after = &list[list.partition_point(|&b| b <= a)..];
        let parent = regions.parent[a as usize];
        let children = regions.children(parent as usize);
        if parent != of || best.is_empty() {
            of = parent;
            best.clear();
            best.try_resize(children.len(), [Wide::default(); 2])?;
        }
        let first = all.pairs;
        let ranked = children.len() <= MAX_RANKS;
        let mut ranks = Vec::new();
        for &b in after {
            if !children.contains(&(b as usize)) {
                return Err(invalid("a pair of the sibling graph that are no siblings"));
            }
            let joined = joined(main, &mut amounts)?;
            for (x, other) in [(a, b), (b, a)] {
                let best = &mut best[x as usize - children.start];
                let more =
                    joined[0].above(best[0]) || (joined[0] == best[0] && joined[1].above(best[1]));
                if partner[x as usize] == 0 || more {
                    (*best, partner[x as usize]) = (joined, other);
                }
            }
            if ranked {
                let rank = |x: u32| x - id(children.start) + 1;
                ranks.push(rank(a) << 16 | rank(b));
            }
            all.pairs += 1;
        }
        if ranked {
            offsets[parent as usize + 1] += all.pairs - first;
        } else if let Some(last) = all.without.last_mut().filter(|last| last.end == first) {
            last.end = all.pairs;
        } else if all.pairs > first {
            all.without.push(first..all.pairs);
        }
        if with_rows {
            writer.write_values(Values::U32(&ranks))?;
        }
        Ok(())
    };
    let mut failed = None;
    tree.read_siblings(memory, window, |lists, _| {
        let mut reader = lists.reader(memory, SIBLING_BATCH, LISTS as usize)?;
        for from in (0..tree.regions()).step_by(LISTS as usize) {
            let some = from..tree.regions().min(from.saturating_add(LISTS));
            let mut each = |a: u32, _: u64, list: &[u32]| {
                if failed.is_none() {
                    failed = row(a, list).err();
                }
            };
            lists.scan(&mut reader, some, |_| true, &mut each)?;
            if failed.is_some() {
                break;
            }
        }
        Ok(())
    })?;
    if let Some(e) = failed {
        return Err(e);
    }
    if all.pairs != stored.pairs {
        return Err(invalid("a stored measure of another map tree"));
    }
    if with_rows {
        writer.end_array()?;
        let mut sum = 0;
        for offset in whole_mut(&mut offsets) {
            sum += *offset;
            *offset = sum;
        }
        writer.begin_array("matrix.offsets", Element::U64, chunk(Element::U64))?;
        writer.write_values(Values::U64(whole(&offsets)))?;
        writer.end_array()?;
    }
    column(writer, "regions.partner", count, |g| partner[g])?;
    Ok(all)
}

/// The amount between the siblings of the next pair, both directions added exactly: two
/// numbers of which the first decides, and between equals the second.
fn joined<S: ByteSource>(
    kind: &Kind,
    amounts: &mut [Column<'_, S>],
) -> Result<[Wide; 2], BuildError> {
    let (one, other) = both_of(kind, amounts)?;
    let Some(other) = other else {
        return Ok([one, Wide::default()]);
    };
    if !kind.float() {
        return Ok([one.plus(other), Wide::default()]);
    }
    // The float nearest to the sum, and exactly what it leaves out (Knuth's two-sum).
    let (a, b) = (one.float(), other.float());
    let sum = a + b;
    let part = sum - a;
    let rest = (a - (sum - part)) + (b - part);
    Ok([sum, rest].map(Wide::of_float))
}

/// The amounts of the next pair: of a directed graph those of both directions.
fn both_of<S: ByteSource>(
    kind: &Kind,
    amounts: &mut [Column<'_, S>],
) -> Result<(Wide, Option<Wide>), BuildError> {
    let mut next = amounts.iter_mut().map(|amounts| amounts.next(kind));
    let one = next.next().transpose()?.unwrap_or_default();
    Ok((one, next.next().transpose()?))
}

/// Writes the arrays of the measure `kind`, the one of place `place` in the map, from what is
/// stored, and gives the least and the largest amount of the matrix; `None` when the two
/// directions of a pair are past its type.
pub(super) fn measure<S: ByteSource, K: ByteSink>(
    (kind, place): (&Kind, usize),
    stored: &StoredMeasure<'_, S>,
    matrix: &Matrix,
    regions: &Regions,
    memory: &Memory,
    writer: &mut MapWriter<K>,
) -> Result<Option<Ends>, BuildError> {
    let words = widen(kind.words());
    let element = kind.of.element().unwrap_or(Element::U64);
    let same = [widen(regions.count()), matrix.pairs] == [stored.regions, stored.pairs];
    if !same {
        return Err(invalid("a stored measure of another map tree"));
    }
    for (names, count) in stored.parts.iter().zip([stored.regions, stored.pairs]) {
        let of_pairs = names.len() < stored.parts[0].len();
        if of_pairs && regions.nodes[0] == 0 {
            continue;
        }
        for name in *names {
            let mut amounts = stored.part(name, (count, kind.words()), memory)?;
            let array = format!("measures.m{}.{name}", place + 1);
            writer.begin_array(&array, element, chunk(element))?;
            let mut without = matrix.without.iter().filter(|_| of_pairs).peekable();
            let mut at = 0;
            while at < count * words {
                let piece = amounts.piece()?;
                let end = at + widen(piece.len());
                // What the matrix has of this piece: all but the ranges that it has not.
                let mut from = at;
                while from < end {
                    let skip = without
                        .peek()
                        .map_or(end..end, |r| r.start * words..r.end * words);
                    let to = skip.start.min(end);
                    if from < to {
                        let kept = &piece[index(from - at)..index(to - at)];
                        kind.values(kept, |v| Ok(writer.write_values(v)?))?;
                    }
                    from = skip.end.min(end);
                    if skip.end <= end {
                        without.next();
                    }
                }
                at = end;
            }
            writer.end_array()?;
        }
    }
    let mut amounts = stored.of_pairs(kind, memory)?;
    let mut ends = Some(Ends::default());
    let mut without = matrix.without.iter().peekable();
    for at in 0..matrix.pairs {
        let (one, other) = both_of(kind, &mut amounts)?;
        while without.peek().is_some_and(|r| r.end <= at) {
            without.next();
        }
        if without.peek().is_some_and(|r| r.contains(&at)) {
            continue;
        }
        let sum = other.map_or(Some(one), |other| kind.both(one, other));
        match (&mut ends, sum) {
            (Some(ends), Some(sum)) => ends.take(sum),
            _ => ends = None,
        }
    }
    Ok(ends)
}
