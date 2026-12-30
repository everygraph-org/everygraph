// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The links of the nodes in map order (§ 5.3), from one pass over the graph's lists.
//!
//! A link is seen from each of its ends as a **record** of the row of that end: the map
//! position of the neighbour, whether the pair enters the node, and the amounts of the pair.
//! When they all fit the memory, the pass puts every record in its row. Else the rows are cut into
//! ranges of whole rows that fit, the pass appends each record to the run of its range in the
//! scratch space, and the runs are read back one after another. Then the records of a row are
//! sorted by neighbour, which are different, so neither the threads nor the ranges show in the
//! file.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use everygraph_core::{ByteSink, Memory, NodeArray, SegVec, index, le, par, widen};
use everygraph_format::adjacency::AdjacencyIndex;
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Error, Node, all};

use super::amounts::{Amounts, Events, Kind};
use super::frame::id;
use super::runs::{BUFFER, LEAST_BUFFER, Run, Scratch, buffer, held, locked};
use super::{BuildError, Stop, go_on, invalid};
use crate::array::{array, whole, whole_mut};
use crate::egmap::write::Spooled;
use crate::egmap::{Element, Ends, MapWriter, Values, Wide};

/// Rows that a task sorts.
const ROWS: NonZeroUsize = NonZeroUsize::new(64).expect("not zero");
/// Nodes of which a task reads the degrees.
const NODES: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("not zero");
/// Records of a run that a task puts in their rows.
const RECORDS: NonZeroUsize = NonZeroUsize::new(1 << 14).expect("not zero");
/// The bytes of an array that are made at once, by [`TASKS`] tasks.
pub(super) const BATCH: usize = 2 << 20;
const TASKS: usize = 16;
/// The values of an array that are made at once on one thread.
pub(super) const VALUES: usize = 1 << 16;
/// The values of a chunk of an array of links: 64 KiB of the neighbours (§ 5.2).
const CHUNK: u32 = 16_384;

/// What a row holds of a record. A row has fewer than 2^31 records where it holds more than
/// the neighbour.
pub(super) trait Cell: Send + Sync {
    fn new() -> Self;
    /// Sets it to the neighbour `to`, whether the pair enters the node, and the place in the
    /// row where the amounts of the pair are.
    fn set(&self, to: u32, enters: bool, slot: u32);
    /// The neighbour in the high half; below it, whether the pair enters, and the place.
    fn get(&self) -> u64;
}

/// Of an undirected graph of which only the pairs are counted.
impl Cell for AtomicU32 {
    fn new() -> Self {
        Self::new(0)
    }
    fn set(&self, to: u32, _: bool, _: u32) {
        self.store(to, Relaxed);
    }
    fn get(&self) -> u64 {
        u64::from(self.load(Relaxed)) << 32
    }
}

impl Cell for AtomicU64 {
    fn new() -> Self {
        Self::new(0)
    }
    fn set(&self, to: u32, enters: bool, slot: u32) {
        let low = u32::from(enters) << 31 | slot;
        self.store(u64::from(to) << 32 | u64::from(low), Relaxed);
    }
    fn get(&self) -> u64 {
        self.load(Relaxed)
    }
}

/// The neighbour of the record whose [`Cell::get`] is `cell`.
fn neighbour(cell: u64) -> u32 {
    le::u32_at(&cell.to_le_bytes(), 4)
}

/// Whether its pair enters the node, and the place of its amounts in the row.
fn pair_of(cell: u64) -> (bool, usize) {
    let low = le::u32_at(&cell.to_le_bytes(), 0);
    (low >> 31 == 1, (low & (u32::MAX >> 1)) as usize)
}

/// The bytes of a row beside its records: where it starts, and how many it has.
const ROW: u64 = 12;

/// The bytes of `rows` rows of `records` records of `record` bytes together.
pub(super) fn rows_bytes(rows: u64, records: u64, record: u64) -> u64 {
    records * record + ROW * rows + 8
}

/// The bytes of a record of `amounts` in a row, and in a run.
pub(super) fn record_bytes(amounts: &Amounts<'_>, directed: bool) -> (u64, usize) {
    let pair = 8 * amounts.pair_words();
    let cell = if narrow(amounts, directed) { 4 } else { 8 };
    (cell + widen(pair), 8 + usize::from(directed) + pair)
}

/// Whether a row holds only the neighbours: a [`Cell`] of 4 bytes.
pub(super) fn narrow(amounts: &Amounts<'_>, directed: bool) -> bool {
    !directed && amounts.pair_words() == 0
}

/// The graph as the stage of the links reads it.
pub(super) struct Lists<'a> {
    pub(super) index: &'a AdjacencyIndex,
    pub(super) source: &'a Compressed<'a>,
    pub(super) directed: bool,
    pub(super) amounts: &'a Amounts<'a>,
    pub(super) events: &'a Events<'a>,
    pub(super) workers: usize,
    pub(super) stop: &'a Stop<'a>,
    /// The map position of each node.
    pub(super) inverse: &'a [u32],
}

/// The degree of every node, by map position (§ 3.3).
pub(super) struct Degrees {
    /// Its neighbours.
    pub(super) links: NodeArray<AtomicU32>,
    /// A bit for each node that has a kept loop.
    loops: NodeArray<AtomicU64>,
}

impl Degrees {
    /// Those of a graph without nodes.
    pub(super) fn none(memory: &Memory) -> Result<Self, BuildError> {
        Ok(Self {
            links: array(memory, "map degrees", 0, |_| AtomicU32::new(0))?,
            loops: array(memory, "map loops", 0, |_| AtomicU64::new(0))?,
        })
    }

    /// Writes `adjacency.offsets`, and `adjacency.loops` where a node has one.
    pub(super) fn write<K: ByteSink>(&self, writer: &mut MapWriter<K>) -> Result<(), BuildError> {
        let mut sum = 0;
        let ends = self.links.iter().map(|l| {
            sum += u64::from(l.load(Relaxed));
            sum
        });
        writer.begin_array("adjacency.offsets", Element::U64, chunk(Element::U64))?;
        let mut all = [0].into_iter().chain(ends).peekable();
        while all.peek().is_some() {
            let some: Vec<u64> = all.by_ref().take(VALUES).collect();
            writer.write_values(Values::U64(&some))?;
        }
        writer.end_array()?;
        let bits = |(word, bits): (u32, &AtomicU64)| {
            let bits = bits.load(Relaxed);
            (0..64)
                .filter(move |b| bits >> b & 1 == 1)
                .map(move |b| 64 * word + b)
        };
        let mut loops = (0..).zip(self.loops.iter()).flat_map(bits).peekable();
        if loops.peek().is_none() {
            return Ok(());
        }
        writer.begin_array("adjacency.loops", Element::U32, chunk(Element::U32))?;
        while loops.peek().is_some() {
            let some: Vec<u32> = loops.by_ref().take(VALUES).collect();
            writer.write_values(Values::U32(&some))?;
        }
        Ok(writer.end_array()?)
    }

    pub(super) fn has_loop(&self, p: usize) -> bool {
        self.loops[p / 64].load(Relaxed) >> (p % 64) & 1 == 1
    }

    pub(super) fn links(&self, p: usize) -> u32 {
        self.links[p].load(Relaxed)
    }

    pub(super) fn degree(&self, p: usize) -> u64 {
        u64::from(self.links(p)) + 2 * u64::from(self.has_loop(p))
    }
}

/// A link of a row: the neighbour, and where the amounts of its pair are in each direction.
#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    pub(super) to: u32,
    pub(super) leaves: Option<usize>,
    pub(super) enters: Option<usize>,
}

/// The rows of a range of map positions.
pub(super) struct Rows<'a, C> {
    amounts: &'a Amounts<'a>,
    pub(super) range: Range<usize>,
    /// Where the records of each row start, and past the last their number.
    starts: NodeArray<u64>,
    /// The records of each row.
    used: NodeArray<AtomicU32>,
    cells: NodeArray<C>,
    /// The amounts of each record, in the order in which they came to their row.
    pairs: NodeArray<AtomicU64>,
}

impl<'a, C: Cell> Rows<'a, C> {
    /// Rows without a record, with room for `most[p]` in the row `p`.
    fn new(
        memory: &Memory,
        amounts: &'a Amounts<'a>,
        range: Range<usize>,
        most: &[AtomicU32],
    ) -> Result<Self, BuildError> {
        let mut starts = array(memory, "map rows", range.len() + 1, |_| 0_u64)?;
        let mut all = 0;
        for (start, most) in whole_mut(&mut starts)[1..]
            .iter_mut()
            .zip(&most[range.clone()])
        {
            all += u64::from(most.load(Relaxed));
            *start = all;
        }
        let used = array(memory, "map rows", range.len(), |_| AtomicU32::new(0))?;
        let cells = array(memory, "map links", index(all), |_| C::new())?;
        let words = index(all) * amounts.pair_words();
        let pairs = array(memory, "map amounts", words, |_| AtomicU64::new(0))?;
        Ok(Self {
            amounts,
            range,
            starts,
            used,
            cells,
            pairs,
        })
    }

    /// Adds a record to the row of `p`.
    fn put(&self, p: usize, to: u32, enters: bool, pair: &[u64]) -> Result<(), BuildError> {
        let row = p - self.range.start;
        let slot = self.used[row].fetch_add(1, Relaxed);
        let at = self.starts[row] + u64::from(slot);
        if at >= self.starts[row + 1] || (slot >> 31 == 1 && size_of::<C>() > 4) {
            return Err(invalid(
                "a node with more links than its list says, or 2^31",
            ));
        }
        self.cells[index(at)].set(to, enters, slot);
        let words = &whole(&self.pairs)[index(at) * pair.len()..][..pair.len()];
        for (word, x) in words.iter().zip(pair) {
            word.store(*x, Relaxed);
        }
        Ok(())
    }

    /// Sorts every row, and gives each node the number of its neighbours.
    fn sort(&mut self, links: &NodeArray<AtomicU32>) {
        let (used, first) = (&self.used, self.range.start);
        let row = |i: usize, row: &mut [C]| {
            let row = &mut row[..used[i].load(Relaxed) as usize];
            row.sort_unstable_by_key(C::get);
            let mut last = None;
            let new = row.iter().filter(|c| {
                let to = Some(neighbour(c.get()));
                std::mem::replace(&mut last, to) != to
            });
            links[first + i].store(u32::try_from(new.count()).unwrap_or(u32::MAX), Relaxed);
        };
        par::for_each_range_mut(whole_mut(&mut self.cells), whole(&self.starts), ROWS, row);
    }

    /// The places of all records of the rows of the positions `rows`.
    pub(super) fn places(&self, rows: Range<usize>) -> Range<usize> {
        let of = |p: usize| index(self.starts[p - self.range.start]);
        of(rows.start)..of(rows.end)
    }

    /// Calls `f` with the map position of a row and a link of it, for each link whose first
    /// record is in `places`: by row, then by neighbour.
    pub(super) fn each(&self, places: Range<usize>, mut f: impl FnMut(usize, Link)) {
        let starts = whole(&self.starts);
        let cells = whole(&self.cells);
        let mut row = starts.partition_point(|&s| index(s) <= places.start) - 1;
        let mut at = places.start;
        while at < places.end {
            let start = index(starts[row]);
            let end = start + self.used[row].load(Relaxed) as usize;
            while at < end.min(places.end) {
                let cell = cells[at].get();
                let to = neighbour(cell);
                let twin = |other: usize| {
                    (start..end).contains(&other) && neighbour(cells[other].get()) == to
                };
                if at == 0 || !twin(at - 1) {
                    let (mut leaves, mut enters) = (None, None);
                    let second = twin(at + 1).then(|| cells[at + 1].get());
                    for cell in [Some(cell), second].into_iter().flatten() {
                        let (there, pair) = pair_of(cell);
                        *if there { &mut enters } else { &mut leaves } = Some(start + pair);
                    }
                    f(self.range.start + row, Link { to, leaves, enters });
                }
                at += 1;
            }
            row += 1;
            at = at.max(starts.get(row).map_or(usize::MAX, |&s| index(s)));
        }
    }

    /// Puts the words `words` of the amounts of the pair at `place` in `out`.
    pub(super) fn pair(&self, place: usize, words: &Range<usize>, out: &mut [u64]) {
        let all = &whole(&self.pairs)[place * self.amounts.pair_words()..];
        for (out, word) in out.iter_mut().zip(&all[words.clone()]) {
            *out = word.load(Relaxed);
        }
    }

    /// Makes `width` bytes a record with `make`, for the records of all rows and in their
    /// order, a batch at a time, and hands them to `give`.
    fn batches<T: Send>(
        &self,
        width: usize,
        make: impl Fn(Range<usize>) -> Vec<T> + Send + Sync,
        mut give: impl FnMut(&[T]) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        let batch = BATCH / width;
        let grain = NonZeroUsize::new(batch / TASKS).unwrap_or(NonZeroUsize::MIN);
        for from in (0..self.cells.len()).step_by(batch) {
            let len = batch.min(self.cells.len() - from);
            let parts = par::map_ranges(len, grain, |r| make(from + r.start..from + r.end));
            parts.iter().try_for_each(|part| give(part))?;
        }
        Ok(())
    }

    /// Gives the values of `column` to `write`.
    fn write(
        &self,
        column: Column<'_>,
        mut write: impl FnMut(Values<'_>) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        match column {
            Column::Targets => {
                let make = |places| {
                    let mut out = Vec::new();
                    self.each(places, |_, link| out.push(link.to));
                    out
                };
                self.batches(4, make, |v| write(Values::U32(v)))
            }
            Column::Dir => {
                let make = |places| {
                    let mut out = Vec::new();
                    self.each(places, |_, link| {
                        let of = |there: Option<usize>, way| there.map_or(0_u8, |_| way);
                        out.push(of(link.leaves, 1) | of(link.enters, 2));
                    });
                    out
                };
                self.batches(4, make, |v| write(Values::U8(v)))
            }
            Column::Amounts(kind, enters) => {
                let make = |places| {
                    let mut out = Vec::new();
                    self.each(places, |_, link| {
                        let mut words = [0; 4];
                        let words = &mut words[..kind.words()];
                        if let Some(place) = if enters { link.enters } else { link.leaves } {
                            self.pair(place, &kind.pair, words);
                        }
                        out.extend_from_slice(words);
                    });
                    out
                };
                self.batches(8 * kind.words(), make, |v| kind.values(v, &mut write))
            }
        }
    }

    /// The least and the largest amount of `kind` between two nodes, `None` when the two
    /// directions of a pair are past its type.
    fn ends(&self, kind: &Kind) -> Option<Ends> {
        let grain = NonZeroUsize::new(BATCH / 64).unwrap_or(NonZeroUsize::MIN);
        let parts = par::map_ranges(self.cells.len(), grain, |places| {
            let mut ends = Some(Ends::default());
            // How many pairs a link is: one, two, or both of these.
            let mut pairs = [false; 2];
            self.each(places, |_, link| {
                let (one, other) = (link.leaves.or(link.enters), link.leaves.and(link.enters));
                if kind.pair.is_empty() {
                    pairs[usize::from(other.is_some())] = true;
                    return;
                }
                let of = |place: Option<usize>| {
                    let mut words = [0; 4];
                    let words = &mut words[..kind.words()];
                    self.pair(place?, &kind.pair, words);
                    Some(kind.amount(words))
                };
                let sum = match (of(one), of(other)) {
                    (Some(a), Some(b)) => kind.both(a, b),
                    (a, _) => a,
                };
                match (&mut ends, sum) {
                    (Some(ends), Some(sum)) => ends.take(sum),
                    _ => ends = None,
                }
            });
            for (many, _) in (1..).zip(pairs).filter(|&(_, there)| there) {
                ends.iter_mut()
                    .for_each(|e| e.take(Wide::of_words(&[many, 0])));
            }
            ends
        });
        parts.into_iter().fold(Some(Ends::default()), both_ends)
    }
}

/// The least and the largest of `one` and of `other`; `None` when either is past its type.
pub(super) fn both_ends(one: Option<Ends>, other: Option<Ends>) -> Option<Ends> {
    let (mut one, other) = (one?, other?);
    one.join(other);
    Some(one)
}

/// An array with a value for each link.
#[derive(Clone, Copy)]
pub(super) enum Column<'k> {
    Targets,
    Dir,
    /// The amounts of a measure, of the pairs that enter the node of the row or of the others.
    Amounts(&'k Kind, bool),
}

/// The arrays of the links of a graph with `amounts`, the main measure first, by name.
pub(super) fn columns<'a>(amounts: &'a Amounts<'_>, directed: bool) -> Vec<(String, Column<'a>)> {
    let main = &amounts.kinds[0];
    let mut all = vec![("adjacency.targets".to_owned(), Column::Targets)];
    if directed {
        all.push(("adjacency.dir".into(), Column::Dir));
    }
    if !main.pair.is_empty() {
        let ways: &[_] = if directed {
            &[("links.out", false), ("links.in", true)]
        } else {
            &[("links", false)]
        };
        let of = |&(name, enters): &(&str, bool)| {
            (format!("measures.m1.{name}"), Column::Amounts(main, enters))
        };
        all.extend(ways.iter().map(of));
    }
    all
}

impl Column<'_> {
    pub(super) fn element(self) -> Element {
        match self {
            Column::Targets => Element::U32,
            Column::Dir => Element::U8,
            Column::Amounts(kind, _) => kind.of.element().unwrap_or(Element::U64),
        }
    }
}

/// The values of a chunk of `element`: as many as [`CHUNK`], or as many as fit 1 MiB.
pub(super) fn chunk(element: Element) -> u32 {
    if element == Element::U8 {
        4 * CHUNK
    } else {
        CHUNK
    }
}

impl Lists<'_> {
    /// The most records of the row of each node, by map position: its list, and for a directed
    /// graph the lists that name it, which take a pass of their own.
    pub(super) fn lengths(&self, memory: &Memory) -> Result<Degrees, BuildError> {
        let n = self.inverse.len();
        let links = array(memory, "map degrees", n, |_| AtomicU32::new(0))?;
        let loops = array(memory, "map loops", n.div_ceil(64), |_| AtomicU64::new(0))?;
        par::for_each_range(n, NODES, |nodes| {
            let degrees = self.index.degrees(id(nodes.start)..id(nodes.end));
            for (degree, &p) in degrees.zip(&self.inverse[nodes]) {
                links[p as usize].store(degree, Relaxed);
            }
        });
        if self.directed {
            self.pass(
                memory,
                || (),
                |(), _, _, list| {
                    let more = |v: &Node<'_>| {
                        links[self.inverse[v.index()] as usize].fetch_add(1, Relaxed)
                    };
                    if list.iter().map(more).any(|before| before == u32::MAX) {
                        return Err(invalid("a node with 2^32 links or more"));
                    }
                    Ok(())
                },
            )?;
        }
        Ok(Degrees { links, loops })
    }

    /// A pass over the lists: calls `body(state, node, first, list)` with each, where `first` is
    /// its first entry and `state` the thread's, made by `init`, and gives the states back.
    fn pass<W: Send>(
        &self,
        memory: &Memory,
        init: impl Fn() -> W + Sync,
        body: impl Fn(&mut W, usize, u64, &[Node<'_>]) -> Result<(), BuildError> + Sync,
    ) -> Result<Vec<W>, BuildError> {
        let failed = Mutex::new(None);
        let settings = self.source.settings();
        let passed = EdgeMap::with(self.source, memory, settings, |plan| {
            let (_, states) =
                plan.scan_keep((), all, &init, |(): &mut (), (), _, row, worker| {
                    let done = go_on(self.stop).and_then(|()| {
                        body(worker.scratch, row.node.index(), row.first_entry, row.list)
                    });
                    match done {
                        Ok(()) => ControlFlow::Continue(()),
                        Err(e) => {
                            locked(&failed).get_or_insert(e);
                            ControlFlow::Break(Error::Invalid("the links of a map"))
                        }
                    }
                })?;
            Ok::<_, Error>(states)
        });
        match locked(&failed).take() {
            Some(e) => Err(e),
            None => Ok(passed?),
        }
    }

    /// The pass over the lists that calls `put(state, p, to, enters, pair)` for each record.
    fn records<W: Send>(
        &self,
        memory: &Memory,
        degrees: &Degrees,
        init: impl Fn() -> W + Sync,
        put: impl Fn(&mut W, u32, u32, bool, &[u64]) -> Result<(), BuildError> + Sync,
    ) -> Result<Vec<W>, BuildError> {
        self.pass(memory, init, |state, u, first, list| {
            let p = self.inverse[u];
            self.amounts
                .each(self.events, first, list.len(), |i, pair| {
                    let v = list[i].index();
                    if u == v {
                        let p = p as usize;
                        degrees.loops[p / 64].fetch_or(1 << (p % 64), Relaxed);
                        return Ok(());
                    }
                    let q = self.inverse[v];
                    put(state, p, q, false, pair)?;
                    if self.directed {
                        put(state, q, p, true, pair)?;
                    }
                    Ok(())
                })
        })
    }

    /// Writes the arrays of the links, and calls `each` with the rows of each range, in their
    /// order: all rows at once, or with a `scratch` ranges of at most `most` bytes. `degrees`
    /// has the most records of each row, and then its neighbours. Gives the least and the
    /// largest amount of each measure between two nodes, `None` for one past its type.
    pub(super) fn write<C: Cell, K: ByteSink, S: ByteSink + Send>(
        &self,
        memory: &Memory,
        most: u64,
        degrees: &Degrees,
        writer: &mut MapWriter<K>,
        scratch: Option<&mut Scratch<S>>,
        mut each: impl FnMut(&Rows<'_, C>, Option<&mut Scratch<S>>) -> Result<(), BuildError>,
    ) -> Result<Vec<Option<Ends>>, BuildError> {
        let columns = columns(self.amounts, self.directed);
        let kinds = self.amounts.kinds.iter();
        let mut ends: Vec<_> = kinds.map(|_| Some(Ends::default())).collect();
        let mut settle = |rows: &mut Rows<'_, C>| {
            rows.sort(&degrees.links);
            for (ends, kind) in ends.iter_mut().zip(&self.amounts.kinds) {
                *ends = both_ends(*ends, rows.ends(kind));
            }
            go_on(self.stop)
        };
        let links = whole(&degrees.links);
        let Some(scratch) = scratch else {
            let mut rows = Rows::<C>::new(memory, self.amounts, 0..links.len(), links)?;
            self.records(
                memory,
                degrees,
                || (),
                |(), p, to, enters, pair| rows.put(p as usize, to, enters, pair),
            )?;
            settle(&mut rows)?;
            each(&rows, None)?;
            for (name, column) in columns {
                writer.begin_array(&name, column.element(), chunk(column.element()))?;
                rows.write(column, |values| Ok(writer.write_values(values)?))?;
                writer.end_array()?;
                go_on(self.stop)?;
            }
            return Ok(ends);
        };
        let ranges = cut(links, record_bytes(self.amounts, self.directed).0, most);
        let runs = self.runs(memory, &ranges, most, degrees, scratch)?;
        // The first array goes to the file, and the others wait in the scratch space.
        let (name, first) = &columns[0];
        writer.begin_array(name, first.element(), chunk(first.element()))?;
        let entries = links.iter().map(|l| u64::from(l.load(Relaxed))).sum();
        let mut waiting = Vec::new();
        for (name, column) in &columns[1..] {
            let (element, chunk) = (column.element(), chunk(column.element()));
            let base = scratch.take(Spooled::scratch(entries, element.width(), chunk));
            waiting.push(Spooled::new(memory, (name, element, chunk), base)?);
        }
        for (range, run) in ranges.iter().zip(runs) {
            let mut rows = Rows::<C>::new(memory, self.amounts, range.clone(), links)?;
            self.load(&run, scratch, memory, &rows)?;
            settle(&mut rows)?;
            each(&rows, Some(scratch))?;
            rows.write(*first, |values| Ok(writer.write_values(values)?))?;
            for ((_, column), array) in columns[1..].iter().zip(&mut waiting) {
                rows.write(*column, |v| Ok(array.write(v, &mut scratch.sink)?))?;
            }
        }
        writer.end_array()?;
        for array in waiting {
            writer.add_spooled(array, &mut scratch.sink)?;
        }
        Ok(ends)
    }

    /// The pass over the lists into a run for each of `ranges`, which holds at most `most`
    /// bytes beside its readers.
    fn runs<S: ByteSink + Send>(
        &self,
        memory: &Memory,
        ranges: &[Range<usize>],
        most: u64,
        degrees: &Degrees,
        scratch: &mut Scratch<S>,
    ) -> Result<Vec<Run>, BuildError> {
        let record = record_bytes(self.amounts, self.directed).1;
        let runs: Vec<Run> = ranges
            .iter()
            .map(|range| {
                let rows = whole(&degrees.links)[range.clone()].iter();
                let most: u64 = rows.map(|l| u64::from(l.load(Relaxed))).sum();
                Run::new(scratch, most * widen(record))
            })
            .collect();
        let gathered = most / widen(ranges.len() * self.workers);
        let gathered = index(gathered.clamp(widen(LEAST_BUFFER), widen(BUFFER)));
        let shared = Mutex::new(scratch);
        let states = self.records(
            memory,
            degrees,
            Vec::<SegVec<u8>>::new,
            |buffers, p, to, enters, pair| {
                while buffers.len() < ranges.len() {
                    buffers.push(buffer(memory, gathered)?);
                }
                let at = ranges.partition_point(|r| r.end <= p as usize);
                let buffer = &mut buffers[at];
                if buffer.len() + record > gathered {
                    runs[at].append(&shared, held(buffer))?;
                    buffer.clear();
                }
                buffer.try_extend_from_slice(&p.to_le_bytes())?;
                buffer.try_extend_from_slice(&to.to_le_bytes())?;
                if self.directed {
                    buffer.try_push(enters.into())?;
                }
                for word in pair {
                    buffer.try_extend_from_slice(&word.to_le_bytes())?;
                }
                Ok(())
            },
        )?;
        for (buffer, run) in states.iter().flat_map(|s| s.iter().zip(&runs)) {
            run.append(&shared, held(buffer))?;
        }
        Ok(runs)
    }

    /// Puts the records of `run` in their rows.
    fn load<C: Cell, S: ByteSink>(
        &self,
        run: &Run,
        scratch: &Scratch<S>,
        memory: &Memory,
        rows: &Rows<'_, C>,
    ) -> Result<(), BuildError> {
        let record = record_bytes(self.amounts, self.directed).1;
        let head = record - 8 * self.amounts.pair_words();
        run.read(scratch, memory, record, |bytes| {
            go_on(self.stop)?;
            let done = par::map_ranges(bytes.len() / record, RECORDS, |r| {
                let mut pair = [0; 32];
                let pair = &mut pair[..self.amounts.pair_words()];
                bytes[r.start * record..r.end * record]
                    .chunks_exact(record)
                    .try_for_each(|b| {
                        let [p, to] = [0, 4].map(|at| u32::from_le_bytes(le::array(b, at)));
                        for (word, bytes) in pair.iter_mut().zip(b[head..].as_chunks::<8>().0) {
                            *word = u64::from_le_bytes(*bytes);
                        }
                        rows.put(p as usize, to, self.directed && b[8] == 1, pair)
                    })
            });
            done.into_iter().collect()
        })
    }
}

/// Cuts the rows, of which `most` has the most records of each, `record` bytes each, into
/// ranges of at most `bytes` bytes; a longer row has a range of its own.
fn cut(most: &[AtomicU32], record: u64, bytes: u64) -> Vec<Range<usize>> {
    let (mut ranges, mut from, mut sum) = (Vec::new(), 0, 8);
    for (p, most) in most.iter().enumerate() {
        let row = u64::from(most.load(Relaxed)) * record + ROW;
        if sum + row > bytes && p > from {
            ranges.push(from..p);
            (from, sum) = (p, 8);
        }
        sum += row;
    }
    ranges.push(from..most.len());
    ranges
}
