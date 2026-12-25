// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a pair weighs (`docs/spec/graph-semantics.md` § 4.1), read from a graph file: its
//! number of edges, from the events of its entry or from the column that counts the rows
//! summed into it; or its value in a column of the pairs (`docs/spec/eg-columns.md` § 6).
//!
//! The planner reads the columns' types and statistics ([`PairColumn`]), decides whether a
//! column can weigh and whether some pair weighs other than 1, and says where the run reads
//! the weights (`Weighs`). The run reads one weight per entry of its lists, in their
//! order (`Weights::of_entries`); a pair of the projection weighs what its two directions
//! weigh together (`Weights::of_projection`).

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use everygraph_core::{
    ByteSource, Memory, MemoryError, MemoryKind, NodeArray, NodeId, Reservation, index, par, widen,
};
use everygraph_format::adjacency::{Adjacency, AdjacencyEvents, AdjacencyIndex};
use everygraph_format::columns::{
    ColumnError, ColumnLayout, ColumnReader, ColumnStats, ColumnType, Fixed, MAX_LAYOUT_BYTES,
    SectionNames,
};
use everygraph_format::container::{Container, ContainerError, Section};
use everygraph_kernels::edge_map::{Error, one_segment_mut};
use everygraph_kernels::operation::{Call, Needs, Representation};

use crate::planner::{CannotRun, GraphFacts};
use crate::represent::{MERGE_GRAIN, list_error};
use crate::run::{FileAdjacency, RunError};

/// The scopes of the pairs, by the entries of the out- and of the in-lists.
const PAIRS: [&str; 2] = ["adjacency.out.pair", "adjacency.in.pair"];

/// The scope of the events of the pairs.
const EVENTS: &str = "adjacency.out.event";

/// The column of a graph read with `duplicates="sum"` that holds the number of rows
/// summed into each pair (`docs/spec/graph-semantics.md` § 2.4).
const COUNTS: &str = "edges";

/// A column of a graph file with a value per pair that a call can weigh a pair by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairColumn {
    /// Its name.
    pub name: String,
    /// Whether it is no column of the input, but the number of rows summed into each pair.
    pub counts: bool,
    /// Whether each pair has the value 1.
    pub ones: bool,
    /// Why no operation weighs a pair by it, from its statistics.
    pub refused: Option<BadWeights>,
}

/// What a column holds that a weight may not be (`docs/spec/graph-semantics.md` § 2.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadWeights {
    /// Negative values.
    Negative,
    /// NaN values.
    NaN,
    /// Infinite values.
    Infinite,
    /// Finite values whose sum is above [`LARGEST`].
    TooLarge,
    /// Values that are not all 0 and whose sum is below [`SMALLEST`].
    TooSmall,
    /// Values whose smallest positive one and largest one are too far apart for the state
    /// of the operation: only a run sees it, for the statistics have no such value.
    TooFarApart,
}

/// The sums of a column that an operation can use, 0 aside (`docs/spec/graph-semantics.md`
/// § 2.7). An operation sums from that to twice it, but for the rounding of the pair weights:
/// a pair of the projection at both its ends, a kept loop twice. That stays below the
/// largest `f64`, and above the `2^-963` from which on `communities` scales a total to an
/// integer.
const SMALLEST: f64 = f64::from_bits((1023 - 962) << 52);
const LARGEST: f64 = f64::from_bits((1023 + 1022) << 52);

impl PairColumn {
    /// The columns of `file` with a number per pair, of the types that this version reads.
    /// Reads their layouts and statistics, not their values. One whose layout or statistics
    /// are damaged is listed with nothing known of it: a run that weighs by it reads its
    /// layout and its values, and the kernel checks each value.
    ///
    /// # Errors
    ///
    /// [`ContainerError::Read`] when the source fails.
    pub(crate) fn of<S: ByteSource>(file: &Container<S>) -> Result<Vec<Self>, ContainerError> {
        let prefix = SectionNames::new(PAIRS[0], "").layout;
        let names = file.entries().iter();
        let names = names.filter_map(|e| e.name.strip_prefix(&*prefix));
        let mut summed = None;
        let mut columns = Vec::new();
        for name in names {
            let counts = name == COUNTS && {
                if summed.is_none() {
                    summed = Some(sums_rows(file)?);
                }
                summed == Some(true)
            };
            let known = match Stated::of(file, name) {
                Ok(None) => continue,
                Ok(Some(stated)) => stated,
                Err(RunError::Stored(e @ ContainerError::Read(_))) => return Err(e),
                Err(_) => Stated {
                    ones: false,
                    refused: None,
                },
            };
            columns.push(Self {
                name: name.to_owned(),
                counts,
                ones: known.ones,
                refused: known.refused,
            });
        }
        Ok(columns)
    }
}

/// Whether `file` holds a graph read with `duplicates="sum"`, as the record of its
/// out-adjacency says; a record that does not decode says nothing.
fn sums_rows<S: ByteSource>(file: &Container<S>) -> Result<bool, ContainerError> {
    match file.provenance("adjacency.out.index") {
        Ok(Some(p)) => Ok(p.parameters.get("duplicates").is_some_and(|d| d == "sum")),
        Ok(None) => Ok(false),
        Err(e @ ContainerError::Read(_)) => Err(e),
        Err(_) => Ok(false),
    }
}

/// What the statistics of a column of the pairs say.
struct Stated {
    ones: bool,
    refused: Option<BadWeights>,
}

impl Stated {
    /// Of column `name` of `file`; `None` when its values are of no type that a weight is
    /// read from. What it may hold is decided on the values of the input, where the file
    /// keeps them, and not on their sums.
    fn of<S: ByteSource>(file: &Container<S>, name: &str) -> Result<Option<Self>, RunError> {
        let pairs = SectionNames::new(PAIRS[0], name);
        let Some(sums) = Values::of(file, &pairs)? else {
            return Ok(None);
        };
        let ones = sums.ones;
        let events = SectionNames::new(EVENTS, name);
        let values = match file.get(&events.layout) {
            Some(_) => Values::of(file, &events)?,
            None => Some(sums),
        };
        let refused = values.and_then(|v| v.bad());
        Ok(Some(Self { ones, refused }))
    }
}

/// The values of a column, by its statistics.
struct Values {
    /// Whether each is 1.
    ones: bool,
    min: f64,
    max: f64,
    sum: f64,
    nan: bool,
}

impl Values {
    /// Those of the column of these `names`; `None` for a type that no weight is read from.
    fn of<S: ByteSource>(
        file: &Container<S>,
        names: &SectionNames,
    ) -> Result<Option<Self>, RunError> {
        let memory = Memory::unlimited();
        let layout = layout(file, names, &memory)?;
        if number(layout.ty(), &[0; 32]).is_none() {
            return Ok(None);
        }
        let stats = parsed(file, &names.stats, &memory, |b| {
            ColumnStats::parse(b, &layout)
        })?;
        let at = |bytes: [u8; 32]| number(layout.ty(), &bytes).unwrap_or(f64::NAN);
        let range = stats.range.map(|(min, max)| (at(min), at(max)));
        let (min, max) = range.unwrap_or_default();
        let numbers = stats.null_count == 0 && stats.nan_count == 0;
        Ok(Some(Self {
            ones: numbers && range.is_none_or(|r| r == (1.0, 1.0)),
            min,
            max,
            sum: stats.sum,
            nan: stats.nan_count > 0,
        }))
    }

    /// What they hold that a weight may not be.
    fn bad(&self) -> Option<BadWeights> {
        if self.nan {
            Some(BadWeights::NaN)
        } else if self.min.is_infinite() || self.max.is_infinite() {
            Some(BadWeights::Infinite)
        } else if self.min < 0.0 {
            Some(BadWeights::Negative)
        } else if self.sum > LARGEST {
            Some(BadWeights::TooLarge)
        } else if self.max > 0.0 && self.sum < SMALLEST {
            Some(BadWeights::TooSmall)
        } else {
            None
        }
    }
}

/// What `parse` makes of section `name` of `file`, a layout (a few numbers for each batch
/// of 2^26 rows or fewer) or statistics (112 bytes), read whole.
fn parsed<S: ByteSource, T>(
    file: &Container<S>,
    name: &str,
    memory: &Memory,
    parse: impl FnOnce(&[u8]) -> Result<T, ColumnError>,
) -> Result<T, RunError> {
    let section = file.section(name)?;
    if section.len() > MAX_LAYOUT_BYTES {
        return Err(ColumnError::TooLarge("a layout over 16 MiB").into());
    }
    let mut bytes = NodeArray::try_from_fn(memory, PURPOSE, index(section.len()), |_| 0)?;
    let bytes = one_segment_mut(&mut bytes)?;
    section.read_at(0, bytes).map_err(ColumnError::from)?;
    Ok(parse(bytes)?)
}

fn layout<S: ByteSource>(
    file: &Container<S>,
    names: &SectionNames,
    memory: &Memory,
) -> Result<ColumnLayout, RunError> {
    parsed(file, &names.layout, memory, ColumnLayout::parse)
}

/// The number that starts `bytes`, as a column of type `ty` stores it; `None` for a type
/// that no weight is read from. The ingest writes sums as `float64` and counts as `uint64`.
fn number(ty: ColumnType, bytes: &[u8]) -> Option<f64> {
    match ty {
        ColumnType::Float64 => Some(<f64 as Fixed>::from_le(bytes)),
        ColumnType::UInt64 => Some(count(<u64 as Fixed>::from_le(bytes))),
        _ => None,
    }
}

/// A number of edges as a weight.
#[expect(
    clippy::cast_precision_loss,
    reason = "exact below 2^53, else rounded once"
)]
fn count(edges: u64) -> f64 {
    edges as f64
}

/// Where a run reads what a pair weighs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Weighs<'a> {
    /// Every pair of the graph file weighs 1.
    One,
    /// The number of events of its entry.
    Events,
    /// Its value in this column of the pairs.
    Column(&'a str),
}

impl<'a> Weighs<'a> {
    /// Where a run of `call` on `graph` reads them.
    pub(crate) fn of(call: &'a Call, graph: &'a GraphFacts) -> Self {
        let Ok(needs) = call.needs(graph.directed) else {
            return Self::One;
        };
        let columns = &graph.hints.pairs;
        let column = if needs.uses(Representation::Property) {
            named(call, columns)
        } else if !needs.uses(Representation::Events) {
            None
        } else if graph.repeats {
            return Self::Events;
        } else {
            columns.iter().find(|c| c.counts)
        };
        column
            .filter(|c| !c.ones)
            .map_or(Self::One, |c| Self::Column(&c.name))
    }

    /// Whether a run gives weights to a reader of these `needs`, of the projection of a
    /// directed graph or not.
    pub(crate) fn read_by(self, needs: &Needs, projection: bool) -> bool {
        weighs(needs) && (projection || self != Self::One)
    }
}

/// Why `call` cannot weigh a pair of `graph` by the column it names, from the statistics of
/// the column.
pub(crate) fn refused(call: &Call, graph: &GraphFacts) -> Option<CannotRun> {
    call.args().column()?;
    match named(call, &graph.hints.pairs) {
        None => Some(CannotRun::NoProperty),
        Some(column) => column.refused.map(CannotRun::BadWeights),
    }
}

/// The section of the column of `file` that a result of `call` depends on, a graph that is
/// `directed` or not: the column that it names, or for the edges of a pair, the number of
/// rows summed into it, never a column of the input called `edges`. Also when its statistics
/// say that each pair weighs 1. The in-adjacency's copy of a column is that of the
/// out-adjacency (`docs/spec/eg-container.md` § 6).
pub(crate) fn input<S: ByteSource>(
    file: &Container<S>,
    call: &Call,
    directed: bool,
) -> Result<Option<String>, ContainerError> {
    let counts = |needs: Needs| needs.uses(Representation::Events);
    let name = match call.args().column() {
        Some(name) => name,
        None if call.needs(directed).is_ok_and(counts) && sums_rows(file)? => COUNTS,
        None => return Ok(None),
    };
    let column = SectionNames::new(PAIRS[0], name).column;
    Ok(file.get(&column).is_some().then_some(column))
}

/// The column of `columns` that `call` names.
fn named<'c>(call: &Call, columns: &'c [PairColumn]) -> Option<&'c PairColumn> {
    let name = call.args().column()?;
    columns.iter().find(|c| c.name == name)
}

/// Whether a reader of these `needs` weighs a pair by more than its being there.
pub(crate) fn weighs(needs: &Needs) -> bool {
    needs.uses(Representation::Events) || needs.uses(Representation::Property)
}

/// The purpose of the weights, as the entries that weigh declare it.
pub(crate) const WEIGHTS: &str = "pair weights";

/// The purpose of what the tasks hold beside them.
const PURPOSE: &str = "weight buffers";

/// Entries of the lists per task.
const GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 16).unwrap();

/// Weights that are read at a time, and the bytes of as many.
const PIECE: usize = 1 << 13;
const PIECE_BYTES: u64 = 8 * PIECE as u64;

/// What [`ColumnReader::read`] holds.
const COLUMN_READ_BYTES: u64 = 1 << 16;

/// The most that a reader of a column holds, with a piece of its values before they are
/// converted.
const READER_BYTES: u64 = COLUMN_READ_BYTES + PIECE_BYTES;

/// The most that the tasks which read the weights hold at once beside them, on `threads`
/// threads: a reader of the column, if one holds them; on a projection one for each
/// direction, with a piece of its weights, and the `lists` bytes of the lists they decode.
pub(crate) fn buffers(weighs: Weighs<'_>, threads: usize, lists: Option<u64>) -> u64 {
    let reader = match weighs {
        Weighs::Column(_) => READER_BYTES,
        Weighs::One | Weighs::Events => 0,
    };
    match lists {
        Some(lists) => widen(threads) * 2 * (reader + PIECE_BYTES) + lists,
        None => widen(threads) * reader,
    }
}

/// The weights of the pairs of a graph file, for a run that reads them as `weighs` says.
pub(crate) struct Weights<'a, S: ByteSource> {
    lists: &'a FileAdjacency<'a, S>,
    weighs: Weighs<'a>,
    /// The layouts of the column by the entries of the out- and of the in-lists.
    layouts: [Option<ColumnLayout>; 2],
    memory: &'a Memory,
}

/// The weights of the entries of the out- or of the in-lists, in their order.
enum Side<'a, S> {
    /// Each is 1.
    One,
    /// The number of events of each.
    Events(&'a AdjacencyEvents<'a>),
    /// The values of a column.
    Column(ColumnType, ColumnReader<'a, Section<'a, S>>),
}

impl<'a, S: ByteSource + Sync> Weights<'a, S> {
    /// Those of the graph file of `lists` for a reader of these `needs`, held in `memory`.
    ///
    /// # Errors
    ///
    /// [`RunError::Stored`] for a damaged column; [`Error::Invalid`] when each pair weighs 1
    /// by the facts of the plan ([`Hints::of`](crate::hints::Hints::of)) and not by the file.
    pub(crate) fn of(
        lists: &'a FileAdjacency<'a, S>,
        weighs: Weighs<'a>,
        needs: &Needs,
        memory: &'a Memory,
    ) -> Result<Self, RunError> {
        if weighs == Weighs::One && needs.uses(Representation::Events) {
            let columns = PairColumn::of(lists.file)?;
            if lists.index.has_events() || columns.iter().any(|c| c.counts && !c.ones) {
                return Err(Error::Invalid("a plan without the edges of a pair").into());
            }
        }
        let mut layouts = [None, None];
        if let Weighs::Column(name) = weighs {
            let sides = 1 + usize::from(lists.inn.is_some());
            for (scope, held) in PAIRS.iter().zip(&mut layouts).take(sides) {
                let names = SectionNames::new(scope, name);
                *held = Some(layout(lists.file, &names, memory)?);
            }
        }
        Ok(Self {
            lists,
            weighs,
            layouts,
            memory,
        })
    }

    /// Those of the `entries` entries of the out-lists, or with `inn` of the in-lists.
    fn side(&self, inn: bool, entries: u64) -> Result<Side<'_, S>, RunError> {
        let at = usize::from(inn);
        let missing = Error::Invalid("no weights beside the lists");
        let (side, rows) = match self.weighs {
            Weighs::One => return Ok(Side::One),
            Weighs::Events => {
                let events = self.lists.events[at].ok_or(missing)?;
                events.check().map_err(Error::Format)?;
                (Side::Events(events), events.entries())
            }
            Weighs::Column(name) => {
                let layout = self.layouts[at].as_ref().ok_or(missing)?;
                let section = self
                    .lists
                    .file
                    .section(&SectionNames::new(PAIRS[at], name).column)?;
                let column = ColumnReader::open(layout, section)?;
                (Side::Column(layout.ty(), column), layout.rows())
            }
        };
        if rows == entries {
            Ok(side)
        } else {
            Err(Error::Invalid("weights: not one per entry").into())
        }
    }

    /// The weight of each entry of the out-lists, or with `inn` of the in-lists, whose
    /// index is `lists`; `None` when each is 1.
    ///
    /// # Errors
    ///
    /// [`RunError::Kernel`] when they do not fit the memory; [`RunError::Stored`] for a
    /// damaged column.
    pub(crate) fn of_entries(
        &self,
        inn: bool,
        lists: &AdjacencyIndex,
    ) -> Result<Option<NodeArray<f64>>, RunError> {
        if self.weighs == Weighs::One {
            return Ok(None);
        }
        let entries = index(lists.entries());
        let side = self.side(inn, lists.entries())?;
        if let Side::Events(events) = side {
            // `side` checked them.
            let counts = |range: Range<usize>| {
                let counts = events.multiplicities_from(widen(range.start));
                counts.expect("checked events").map(count)
            };
            let weights = NodeArray::try_from_chunks(self.memory, WEIGHTS, entries, counts);
            return Ok(Some(weights?));
        }
        let mut weights = zeros(entries, self.memory)?;
        let values = one_segment_mut(&mut weights)?;
        let tasks = values.len().div_ceil(GRAIN.get());
        let cuts = (0..=tasks).map(|t| (t * GRAIN.get()).min(values.len()));
        in_pieces(values, &cuts.collect::<Vec<_>>(), |task, out| {
            side.read(widen(task * GRAIN.get()), out, self.memory)
        })?;
        Ok(Some(weights))
    }

    /// The weight of each entry of the projection whose index is `both`, merged from the
    /// out-lists `out` and the in-lists `inn`: what the entries of the two directions weigh
    /// together, and a loop, which has one in each, what it weighs once
    /// (`docs/spec/graph-semantics.md` § 3). `None` when each is 1.
    ///
    /// # Errors
    ///
    /// As [`of_entries`](Self::of_entries), and those of lists that do not decode.
    pub(crate) fn of_projection(
        &self,
        both: &AdjacencyIndex,
        out: &Adjacency<'_>,
        inn: &Adjacency<'_>,
    ) -> Result<Option<NodeArray<f64>>, RunError> {
        let out = (out, self.side(false, out.index().entries())?);
        let inn = (inn, self.side(true, inn.index().entries())?);
        let mut weights = zeros(index(both.entries()), self.memory)?;
        let values = one_segment_mut(&mut weights)?;
        // The nodes of a task start at this one, and end where those of the next start.
        let first = |task: usize| {
            let v = widen(task) * MERGE_GRAIN;
            u32::try_from(v).map_or(both.nodes(), |v| v.min(both.nodes()))
        };
        let tasks = u64::from(both.nodes()).div_ceil(MERGE_GRAIN);
        let cuts = (0..=index(tasks)).map(first);
        let cuts = cuts.map(|v| index(both.entry_offset(NodeId::new(v)).get()));
        in_pieces(values, &cuts.collect::<Vec<_>>(), |task, values| {
            let nodes = [first(task), first(task + 1)];
            let mut a = Direction::of(&out, nodes, self.memory)?;
            let mut b = Direction::of(&inn, nodes, self.memory)?;
            let mut values = values.iter_mut();
            for v in nodes[0]..nodes[1] {
                merge(v, &mut a, &mut b, &mut values)?;
            }
            match values.next() {
                None => Ok(()),
                Some(_) => Err(OTHER_LISTS.into()),
            }
        })?;
        let ones = par::map_ranges(values.len(), GRAIN, |r| values[r].iter().all(|&w| w == 1.0));
        Ok((!ones.into_iter().all(|ones| ones)).then_some(weights))
    }
}

impl<S: ByteSource> Side<'_, S> {
    /// Writes the weights of the entries from `first` on to `out`; a column's are read
    /// within [`READER_BYTES`] of `memory`.
    fn read(&self, first: u64, out: &mut [f64], memory: &Memory) -> Result<(), RunError> {
        match self {
            Self::One => out.fill(1.0),
            Self::Events(events) => {
                let counts = events.multiplicities_from(first).map_err(Error::Format)?;
                for (w, edges) in out.iter_mut().zip(counts) {
                    *w = count(edges);
                }
            }
            Self::Column(ty, column) => {
                let _reader = memory
                    .reserve(PURPOSE, MemoryKind::Anonymous, COLUMN_READ_BYTES)
                    .map_err(MemoryError::from)?;
                if *ty != ColumnType::UInt64 {
                    return Ok(column.read(first, out)?);
                }
                let mut piece = NodeArray::try_from_fn(memory, PURPOSE, PIECE, |_| 0)?;
                let piece = one_segment_mut(&mut piece)?;
                for (at, out) in (first..).step_by(PIECE).zip(out.chunks_mut(PIECE)) {
                    column.read(at, &mut piece[..out.len()])?;
                    for (w, edges) in out.iter_mut().zip(&*piece) {
                        *w = count(*edges);
                    }
                }
            }
        }
        Ok(())
    }
}

/// The lists of some nodes in one direction, read in order with their weights.
struct Direction<'a, S> {
    lists: &'a Adjacency<'a>,
    side: &'a Side<'a, S>,
    memory: &'a Memory,
    list: Vec<u32>,
    held: Reservation,
    /// The next weights, and the place of the next one.
    piece: NodeArray<f64>,
    at: usize,
    /// The entries whose weights are read after them.
    left: Range<u64>,
}

impl<'a, S: ByteSource> Direction<'a, S> {
    /// The lists of the nodes from `first` to `end`.
    fn of(
        (lists, side): &'a (&Adjacency<'a>, Side<'a, S>),
        [first, end]: [u32; 2],
        memory: &'a Memory,
    ) -> Result<Self, RunError> {
        let [first, end] = [first, end].map(|v| lists.index().entry_offset(NodeId::new(v)).get());
        let piece = index(end - first).min(PIECE);
        Ok(Self {
            lists,
            side,
            memory,
            list: Vec::new(),
            held: Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous),
            piece: NodeArray::try_from_fn(memory, PURPOSE, piece, |_| 0.0)?,
            at: piece,
            left: first..end,
        })
    }

    /// Decodes the list of `v`.
    fn decode(&mut self, v: u32) -> Result<(), RunError> {
        let decoded = (self.lists).neighbors(NodeId::new(v), &mut self.list, &mut self.held);
        let degree = decoded.map_err(list_error)?.len();
        self.list.truncate(degree);
        Ok(())
    }

    /// The weight of the next entry.
    fn weight(&mut self) -> Result<f64, RunError> {
        let piece = one_segment_mut(&mut self.piece)?;
        if self.at == piece.len() {
            let more = index(self.left.end - self.left.start).min(piece.len());
            (self.side).read(self.left.start, &mut piece[..more], self.memory)?;
            self.left.start += widen(more);
            self.at = 0;
        }
        self.at += 1;
        Ok(piece[self.at - 1])
    }
}

/// Writes to `weights` those of the entries of `v` in the projection: the union of its
/// lists in the directions `a` and `b`.
fn merge<'w, S: ByteSource>(
    v: u32,
    a: &mut Direction<'_, S>,
    b: &mut Direction<'_, S>,
    weights: &mut impl Iterator<Item = &'w mut f64>,
) -> Result<(), RunError> {
    a.decode(v)?;
    b.decode(v)?;
    let (mut p, mut q) = (0, 0);
    loop {
        let (s, t) = (a.list.get(p).copied(), b.list.get(q).copied());
        let Some(next) = s.into_iter().chain(t).min() else {
            return Ok(());
        };
        let mut weight = 0.0;
        if s == Some(next) {
            weight += a.weight()?;
            p += 1;
        }
        if t == Some(next) {
            let other = b.weight()?;
            // A loop is the same edge in both lists.
            if next != v {
                weight += other;
            }
            q += 1;
        }
        *weights.next().ok_or(OTHER_LISTS)? = weight;
    }
}

const OTHER_LISTS: Error = Error::Invalid("a projection of other lists");

fn zeros(entries: usize, memory: &Memory) -> Result<NodeArray<f64>, MemoryError> {
    NodeArray::try_from_fn(memory, WEIGHTS, entries, |_| 0.0)
}

/// Calls `f(i, values[cuts[i]..cuts[i + 1]])` for each `i`, in parallel; the first error in
/// their order.
fn in_pieces(
    values: &mut [f64],
    cuts: &[usize],
    f: impl Fn(usize, &mut [f64]) -> Result<(), RunError> + Sync,
) -> Result<(), RunError> {
    let failed = Mutex::new(None);
    par::for_each_range_mut(values, cuts, NonZeroUsize::MIN, |i, piece| {
        if let Err(e) = f(i, piece) {
            let mut failed = failed.lock().unwrap_or_else(PoisonError::into_inner);
            if failed.as_ref().is_none_or(|(first, _)| i < *first) {
                *failed = Some((i, e));
            }
        }
    });
    let failed = failed.into_inner().unwrap_or_else(PoisonError::into_inner);
    failed.map_or(Ok(()), |(_, e)| Err(e))
}
