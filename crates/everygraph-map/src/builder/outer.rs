// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The outer rows (§ 5.3): from each region to each sibling of each region around it.
//!
//! The rows of the nodes give those of the leaves, in parallel. The leaves come in map order,
//! which is the depth-first order of the tree, so one region of each level is open at a time:
//! a region that closes gives its row to its parent, but for its own siblings, which are in
//! the matrix. The regions of one depth close in the order of their ids, so each depth has
//! records of its own and these follow one another in the file.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{
    ByteSink, Memory, MemoryError, MemoryKind, NodeArray, Reservation, ScratchPool, index, le, par,
    widen,
};

use super::BuildError;
use super::amounts::{Amounts, Kind};
use super::frame::{Regions, Shape, id};
use super::links::{BATCH, Cell, Rows, chunk};
use super::runs::{Records, Scratch};
use crate::array::{array, whole, whole_mut};
use crate::egmap::{Element, Ends, MapWriter, Values, Wide};

/// The records of the rows of a task: whole leaves, at least one.
const TASK: usize = 1 << 12;
/// The entries that an open row takes more than twice those of the last time before it is
/// settled again.
const MORE: usize = 1 << 10;

/// Entries of a row: the region of each, and the sums between it and that of the row.
#[derive(Debug, Default)]
struct Row {
    ids: Vec<u32>,
    sums: Vec<u64>,
    /// The entries before this one are in increasing id, each once.
    sorted: usize,
}

impl Row {
    fn push(&mut self, id: u32, sums: &[u64]) {
        self.ids.push(id);
        self.sums.extend_from_slice(sums);
    }

    /// Adds up the entries of one region, each of `width` words, and sorts them.
    fn settle(&mut self, amounts: &Amounts<'_>, width: usize) {
        if self.sorted == self.ids.len() {
            return;
        }
        let mut order: Vec<(u32, usize)> = self.ids.iter().copied().zip(0..).collect();
        order.sort_unstable();
        let mut row = Self::default();
        for (id, at) in order {
            let sums = &self.sums[at * width..][..width];
            if row.ids.last() == Some(&id) {
                let last = row.sums.len() - width;
                amounts.join(&mut row.sums[last..], sums);
            } else {
                row.push(id, sums);
            }
        }
        row.sorted = row.ids.len();
        *self = row;
    }
}

/// The stage: it takes the rows of the nodes in map order ([`add`](Self::add)), and writes its
/// arrays at the end ([`write`](Self::write)).
pub(super) struct Outer<'a> {
    regions: &'a Regions,
    amounts: &'a Amounts<'a>,
    /// The directions of an amount: 1 or 2.
    ways: usize,
    /// The regions that are open, the first a child of the root, each in the one before.
    open: Vec<(u32, Row)>,
    /// The entries of the regions of each depth.
    depths: Vec<Records>,
    /// Where a thread adds up the row of a leaf ([`Table`]).
    room: ScratchPool<u64>,
    /// The entries of each region, one place further.
    offsets: NodeArray<u64>,
    /// The least and the largest amount of each measure; `None` for one past its type.
    ends: Vec<Option<Ends>>,
    /// What the open rows and those that wait for them take.
    _rows: Reservation,
}

impl<'a> Outer<'a> {
    /// The bytes of a record: the region of an entry, and its amounts.
    pub(super) fn record(amounts: &Amounts<'_>, ways: usize) -> usize {
        4 + 8 * ways * amounts.kinds.iter().map(Kind::words).sum::<usize>()
    }

    /// The most bytes that the rows of the open regions of the tree `shape` take, with those of
    /// a batch of leaves; and the words of a [`Table`].
    pub(super) fn bytes(amounts: &Amounts<'_>, ways: usize, shape: &Shape) -> (u64, usize) {
        let entry = widen(4 + 8 * ways * amounts.sum_words());
        // A row is settled when it has twice the entries of the last time, and is then there
        // twice, beside the order of its entries. Vectors double.
        let most = 2 * shape.around() + widen(MORE);
        let open = widen(shape.levels.len()) * 2 * most * entry;
        let settling = 3 * most * (entry + 16);
        // The leaves of the last task are more than the batch: one of any size among them.
        let batch = 2 * (widen(BATCH) + (shape.around() + widen(TASK)) * entry);
        let table = index(shape.around()) * (ways * amounts.sum_words() + 1);
        (open + settling + batch, table)
    }

    /// Of the regions of the tree `shape`, on at most `workers` threads: its records wait in
    /// `scratch`, or without one in memory.
    pub(super) fn new<S: ByteSink>(
        regions: &'a Regions,
        amounts: &'a Amounts<'a>,
        directed: bool,
        memory: &Memory,
        (shape, workers): (&Shape, usize),
        mut scratch: Option<&mut Scratch<S>>,
    ) -> Result<Self, BuildError> {
        let ways = 1 + usize::from(directed);
        let record = Self::record(amounts, ways);
        let (rows, table) = Self::bytes(amounts, ways, shape);
        let rows = memory.reserve("map outer rows", MemoryKind::Anonymous, rows);
        let depths = (shape.levels.iter())
            .map(|level| Records::new(memory, scratch.as_deref_mut(), record, level.outer));
        let depths = depths.collect::<Result<_, _>>()?;
        Ok(Self {
            regions,
            amounts,
            ways,
            open: Vec::new(),
            depths,
            room: ScratchPool::try_new(memory, "map outer tables", workers, table, 0)?,
            offsets: array(memory, "map outer rows", regions.count() + 1, |_| 0)?,
            ends: amounts
                .kinds
                .iter()
                .map(|_| Some(Ends::default()))
                .collect(),
            _rows: rows.map_err(MemoryError::from)?,
        })
    }

    /// The words of an entry's sums.
    fn width(&self) -> usize {
        self.ways * self.amounts.sum_words()
    }

    /// Takes the rows of a range of map positions, which follows the last one.
    pub(super) fn add<C: Cell, S: ByteSink>(
        &mut self,
        rows: &Rows<'_, C>,
        mut scratch: Option<&mut Scratch<S>>,
    ) -> Result<(), BuildError> {
        if rows.range.is_empty() {
            return Ok(());
        }
        let regions = self.regions;
        let leaves = regions.leaf_at(rows.range.start)..regions.leaf_at(rows.range.end - 1) + 1;
        // Tasks of whole leaves, and batches of tasks.
        let entry = 4 + 8 * self.width();
        let (mut tasks, mut from, mut waiting) = (Vec::new(), leaves.start, 0);
        let nodes = |leaf: usize| {
            let nodes = regions.positions(regions.leaves[leaf] as usize);
            nodes.start.max(rows.range.start)..nodes.end.min(rows.range.end)
        };
        let mut size = 0;
        for leaf in leaves.clone() {
            size += rows.places(nodes(leaf)).len();
            if size < TASK && leaf + 1 < leaves.end {
                continue;
            }
            tasks.push(from..leaf + 1);
            waiting += size;
            (from, size) = (leaf + 1, 0);
            if waiting * entry < BATCH && leaf + 1 < leaves.end {
                continue;
            }
            let made = par::map_ranges(tasks.len(), NonZeroUsize::MIN, |t| {
                self.room.with(|room| {
                    let mut table = Table::new(room, self.width());
                    let leaf = |l| (regions.leaves[l], self.leaf(rows, nodes(l), l, &mut table));
                    tasks[t.start].clone().map(leaf).collect::<Vec<_>>()
                })
            });
            for made in made {
                for (leaf, row) in made? {
                    self.take(leaf, &row, scratch.as_deref_mut())?;
                }
            }
            tasks.clear();
            waiting = 0;
        }
        Ok(())
    }

    /// The row of a leaf, its siblings included, from those of its nodes at `nodes`.
    fn leaf<C: Cell>(
        &self,
        rows: &Rows<'_, C>,
        nodes: Range<usize>,
        leaf: usize,
        table: &mut Table<'_>,
    ) -> Row {
        let way = self.amounts.sum_words();
        let leaf = self.regions.leaves[leaf];
        table.open(self.regions, leaf);
        let mut words = [0; 32];
        let words = &mut words[..self.amounts.pair_words()];
        let own = self.regions.positions(leaf as usize);
        rows.each(rows.places(nodes), |_, link| {
            if own.contains(&(link.to as usize)) {
                return;
            }
            let Some(sums) = table.sums(self.regions, link.to) else {
                return;
            };
            let ways = sums.chunks_exact_mut(way).zip([link.leaves, link.enters]);
            for (sums, place) in ways {
                if let Some(place) = place {
                    rows.pair(place, &(0..words.len()), words);
                    self.amounts.add(sums, words);
                }
            }
        });
        table.close(self.regions)
    }

    /// Adds the row of a leaf, or of a part of its nodes, to the open regions.
    fn take<S: ByteSink>(
        &mut self,
        leaf: u32,
        row: &Row,
        mut scratch: Option<&mut Scratch<S>>,
    ) -> Result<(), BuildError> {
        if leaf == 0 {
            return Ok(());
        }
        let first = self.regions.first[leaf as usize] as usize;
        while let Some(&(g, _)) = self.open.last() {
            if self.regions.positions(g as usize).contains(&first) {
                break;
            }
            self.close(scratch.as_deref_mut())?;
        }
        let (deepest, mut path, mut g) = (self.open.last().map_or(0, |o| o.0), Vec::new(), leaf);
        while g != deepest {
            path.push((g, Row::default()));
            g = self.regions.parent[g as usize];
        }
        self.open.extend(path.into_iter().rev());
        self.give(row, 0..row.ids.len());
        Ok(())
    }

    /// Adds the entries `entries` of `row` to the deepest open region.
    fn give(&mut self, row: &Row, entries: Range<usize>) {
        let (width, amounts) = (self.width(), self.amounts);
        let Some((_, own)) = self.open.last_mut() else {
            return;
        };
        if own.ids.len() + entries.len() > 2 * own.sorted + MORE {
            own.settle(amounts, width);
        }
        own.ids.extend_from_slice(&row.ids[entries.clone()]);
        own.sums
            .extend_from_slice(&row.sums[entries.start * width..entries.end * width]);
    }

    /// Closes the deepest open region.
    fn close<S: ByteSink>(&mut self, scratch: Option<&mut Scratch<S>>) -> Result<(), BuildError> {
        let Some((g, mut row)) = self.open.pop() else {
            return Ok(());
        };
        let width = self.width();
        row.settle(self.amounts, width);
        let g = g as usize;
        // The regions nearer the root have the lower ids.
        let siblings = self.regions.child[self.regions.parent[g] as usize];
        let outer = row.ids.partition_point(|&id| id < siblings);
        self.offsets[g + 1] = widen(outer);
        self.keep(g, &row, outer, scratch)?;
        self.give(&row, 0..outer);
        Ok(())
    }

    /// Writes the first `outer` entries of the row of region `g` to the records of its depth.
    fn keep<S: ByteSink>(
        &mut self,
        g: usize,
        row: &Row,
        outer: usize,
        mut scratch: Option<&mut Scratch<S>>,
    ) -> Result<(), BuildError> {
        let depth = usize::from(self.regions.depth[g]);
        let way = self.amounts.sum_words();
        let mut record = Vec::new();
        for (id, sums) in row.ids[..outer]
            .iter()
            .zip(row.sums.chunks_exact(self.width()))
        {
            record.clear();
            record.extend_from_slice(&id.to_le_bytes());
            for (kind, ends) in self.amounts.kinds.iter().zip(&mut self.ends) {
                let of = |sums: &[u64]| self.amounts.settle(kind, sums);
                let amounts: [Option<Wide>; 2] = [
                    of(&sums[..way]),
                    if self.ways == 2 {
                        of(&sums[way..])
                    } else {
                        Some(Wide::default())
                    },
                ];
                let both = match amounts {
                    [Some(one), Some(other)] => kind.both(one, other),
                    _ => None,
                };
                match (ends.as_mut(), both) {
                    (Some(ends), Some(both)) => ends.take(both),
                    _ => *ends = None,
                }
                for amount in &amounts[..self.ways] {
                    let mut words = [0; 4];
                    let words = &mut words[..kind.words()];
                    kind.put(amount.unwrap_or_default(), words);
                    words
                        .iter()
                        .for_each(|w| record.extend_from_slice(&w.to_le_bytes()));
                }
            }
            self.depths[depth].push(scratch.as_deref_mut(), &record)?;
        }
        Ok(())
    }

    /// Writes the arrays, when every row has come, and gives the least and the largest amount
    /// of each measure between two regions of an outer row, `None` for one past its type.
    pub(super) fn write<K: ByteSink, S: ByteSink>(
        mut self,
        writer: &mut MapWriter<K>,
        mut scratch: Option<&mut Scratch<S>>,
    ) -> Result<Vec<Option<Ends>>, BuildError> {
        while !self.open.is_empty() {
            self.close(scratch.as_deref_mut())?;
        }
        if self.ends.iter().any(Option::is_none) {
            return Ok(self.ends);
        }
        let mut all = 0;
        for offset in whole_mut(&mut self.offsets) {
            all += *offset;
            *offset = all;
        }
        writer.begin_array("outer.offsets", Element::U64, chunk(Element::U64))?;
        writer.write_values(Values::U64(whole(&self.offsets)))?;
        writer.end_array()?;
        let scratch = scratch.as_deref();
        let record = Self::record(self.amounts, self.ways);
        writer.begin_array("outer.regions", Element::U32, chunk(Element::U32))?;
        for depth in &self.depths {
            depth.read(scratch, |records| {
                let ids: Vec<u32> = records
                    .chunks_exact(record)
                    .map(|r| le::u32_at(r, 0))
                    .collect();
                Ok(writer.write_values(Values::U32(&ids))?)
            })?;
        }
        writer.end_array()?;
        let mut at = 4;
        for (kind, name) in self.amounts.kinds.iter().zip(1..) {
            let ways: &[&str] = if self.ways == 2 {
                &["outer.out", "outer.in"]
            } else {
                &["outer"]
            };
            for way in ways {
                let element = kind.of.element().unwrap_or(Element::U64);
                writer.begin_array(&format!("measures.m{name}.{way}"), element, chunk(element))?;
                for depth in &self.depths {
                    depth.read(scratch, |records| {
                        let words = records.chunks_exact(record).flat_map(|r| {
                            (0..kind.words()).map(move |w| le::u64_at(r, at + 8 * w))
                        });
                        let words: Vec<u64> = words.collect();
                        kind.values(&words, |v| Ok(writer.write_values(v)?))
                    })?;
                }
                writer.end_array()?;
                at += 8 * kind.words();
            }
        }
        Ok(self.ends)
    }
}

/// The sums of one leaf for each sibling of the regions on its path, by the level of the path
/// and then by id.
#[derive(Debug)]
struct Table<'r> {
    /// The regions on the path from the root to the leaf, and where the children of each start.
    path: Vec<(u32, usize)>,
    /// The words of a place: its sums, and 1 when it has an amount. All are 0 between two rows.
    width: usize,
    words: &'r mut [u64],
    /// The places that have an amount.
    places: Vec<usize>,
    /// The nodes of the last sibling found, and its place.
    last: (Range<u32>, usize),
}

impl<'r> Table<'r> {
    /// A table in `words`, all 0, for sums of `width` words.
    fn new(words: &'r mut [u64], width: usize) -> Self {
        Self {
            path: Vec::new(),
            width: width + 1,
            words,
            places: Vec::new(),
            last: (0..0, 0),
        }
    }

    /// Starts the row of `leaf`.
    fn open(&mut self, regions: &Regions, leaf: u32) {
        self.path.clear();
        let mut g = leaf;
        while g != 0 {
            g = regions.parent[g as usize];
            self.path.push((g, 0));
        }
        self.path.reverse();
        let mut all = 0;
        for (g, start) in &mut self.path {
            *start = all;
            all += regions.children(*g as usize).len();
        }
        self.last = (0..0, 0);
    }

    /// The sums for the sibling, of a region of the path, that holds map position `p`; `None`
    /// when `p` is in the leaf.
    fn sums(&mut self, regions: &Regions, p: u32) -> Option<&mut [u64]> {
        if !self.last.0.contains(&p) {
            let holds =
                |&(g, _): &(u32, usize)| regions.positions(g as usize).contains(&(p as usize));
            let level = self.path.partition_point(holds);
            let (parent, start) = *self.path.get(level.checked_sub(1)?)?;
            let children = regions.children(parent as usize);
            let firsts = &whole(&regions.first)[children.clone()];
            let rank = firsts.partition_point(|&first| first <= p) - 1;
            let nodes = regions.positions(children.start + rank);
            self.last = (id(nodes.start)..id(nodes.end), start + rank);
        }
        let place = self.last.1;
        let words = &mut self.words[place * self.width..][..self.width];
        let (seen, sums) = words.split_last_mut()?;
        if std::mem::replace(seen, 1) == 0 {
            self.places.push(place);
        }
        Some(sums)
    }

    /// The row of the leaf, and an empty table.
    fn close(&mut self, regions: &Regions) -> Row {
        self.places.sort_unstable();
        let mut row = Row::default();
        let mut level = 0;
        for place in self.places.drain(..) {
            while self.path.get(level + 1).is_some_and(|l| l.1 <= place) {
                level += 1;
            }
            let (parent, start) = self.path[level];
            let words = &mut self.words[place * self.width..][..self.width];
            let sibling = regions.child[parent as usize] + id(place - start);
            row.push(sibling, &words[..self.width - 1]);
            words.fill(0);
        }
        row.sorted = row.ids.len();
        row
    }
}
