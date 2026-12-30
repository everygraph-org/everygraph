// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a pair weighs (`docs/spec/graph-semantics.md` § 4.1), read from a graph file: its
//! number of edges, from the events of its entry or from the column that counts the rows
//! summed into it; or its value in a column of the pairs (`docs/spec/eg-columns.md` § 6).
//!
//! The columns' layouts and statistics are read once, when the file is opened
//! ([`PairColumns`]). The planner decides from them ([`PairColumn`]) whether a column can
//! weigh and whether some pair weighs other than 1, and says where the run reads the
//! weights (`Weighs`). The run reads one weight per entry of its lists, in their order
//! (`Weights::beside`); a pair of the projection weighs what its two directions weigh
//! together (`Weights::of_projection`). A kernel that reads the weights as its scan goes on
//! gets a reader of them (`Values`).

use std::fmt;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use everygraph_core::{
    AlignedBuf, ByteSource, Memory, MemoryError, MemoryKind, NodeArray, NodeId, Reservation,
    SEGMENT_ALIGN, index, par, widen,
};
use everygraph_format::adjacency::{Adjacency, AdjacencyEvents, AdjacencyIndex};
use everygraph_format::columns::{
    ColumnError, ColumnLayout, ColumnReader, ColumnStats, ColumnType, Fixed, MAX_LAYOUT_BYTES,
    SectionNames,
};
use everygraph_format::container::{Container, ContainerError, Section};
use everygraph_kernels::edge_map::{Error, Source, one_segment_mut};
use everygraph_kernels::operation::{
    Call, EntryValues, KernelInput, Needs, PairValues, Representation, Shape,
};
use everygraph_kernels::result::EdgeNames;
use everygraph_kernels::weights::Extent;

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
    /// Whether it is the weight column that the graph was read with, by which a call weighs
    /// a pair when it says nothing else (`docs/api-sketch.md` § 2.4).
    pub declared: bool,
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
    /// Finite values whose sum is above `2^1022`, or with negative ones, may be on the way.
    TooLarge,
    /// Values that are not all 0 and whose sum is below `2^-962`.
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

/// The columns of a graph file with a number per pair, of the types that this version
/// reads, with their layouts: read once, when the file is opened, and held for as long.
#[derive(Debug)]
pub struct PairColumns {
    columns: Arc<[PairColumn]>,
    /// Of each column, by the entries of the out-lists, and of the in-lists where the file has
    /// them.
    layouts: Vec<(ColumnLayout, Option<ColumnLayout>)>,
    times: Option<TimeColumns>,
    held: Reservation,
}

/// The columns with the times of the edges of a graph, as its rows were read.
#[derive(Debug)]
struct TimeColumns {
    /// The first and the last time of a pair (`duplicates="sum"`), or one column that has both:
    /// the time of the pair, or of each of its events.
    names: Vec<String>,
    /// Whether they have a value for each event, and not for each pair.
    of_events: bool,
    ty: ColumnType,
    /// Those of the out-lists, and of the in-lists where the file has them.
    layouts: [Vec<ColumnLayout>; 2],
}

impl TimeColumns {
    /// Those of `file`, whose rows were read `with`, and the bytes that they hold.
    fn of<S: ByteSource>(
        file: &Container<S>,
        with: &ReadWith,
    ) -> Result<Option<(Self, u64)>, RunError> {
        let Some(time) = &with.time else {
            return Ok(None);
        };
        let names = if with.sums {
            vec!["first".to_owned(), "last".to_owned()]
        } else {
            vec![time.clone()]
        };
        let of_events = !with.sums && !with.collapses;
        let mut layouts = [Vec::new(), Vec::new()];
        let mut held = 0;
        for (scope, layouts) in scopes(of_events).into_iter().zip(&mut layouts) {
            for name in &names {
                let sections = SectionNames::new(scope, name);
                if file.get(&sections.layout).is_some() {
                    held += framed(file, &sections);
                    layouts.push(layout(file, &sections)?);
                }
            }
        }
        let whole = |side: &Vec<ColumnLayout>| side.len() == names.len();
        if !whole(&layouts[0]) || !(whole(&layouts[1]) || layouts[1].is_empty()) {
            // `verify` says which column is missing.
            return Ok(None);
        }
        let ty = layouts[0][0].ty();
        let times = Self {
            names,
            of_events,
            ty,
            layouts,
        };
        Ok(Some((times, held)))
    }
}

impl PairColumns {
    /// Those of `file`, held in `memory`. Reads their layouts and statistics, not their
    /// values.
    ///
    /// # Errors
    ///
    /// [`RunError::Stored`] when the source fails, or a layout or statistics are damaged;
    /// [`MemoryError`] when they do not fit.
    pub fn of<S: ByteSource>(file: &Container<S>, memory: &Memory) -> Result<Self, RunError> {
        let (most, _) = Self::opening(file);
        let held = memory.reserve(LAYOUTS, MemoryKind::Anonymous, most);
        let mut held = held.map_err(MemoryError::from)?;
        let mut kept = 0;
        let mut columns = Vec::new();
        let mut layouts = Vec::new();
        let names = names(file);
        let read_with = ReadWith::of(file)?;
        for name in names {
            let [out, inn] = PAIRS.map(|scope| SectionNames::new(scope, name));
            let bytes = framed(file, &out) + framed(file, &inn);
            let out = layout(file, &out)?;
            if number(out.ty(), &[0; 32]).is_none() {
                continue;
            }
            let inn = file.get(&inn.layout).map(|_| layout(file, &inn));
            let inn = inn.transpose()?;
            kept += bytes;
            let stated = Stated::of(file, name, &out)?;
            columns.push(PairColumn {
                name: name.to_owned(),
                counts: read_with.sums && name == COUNTS,
                declared: read_with.weight.as_deref() == Some(name),
                ones: stated.ones,
                refused: stated.refused,
            });
            layouts.push((out, inn));
        }
        let times = TimeColumns::of(file, &read_with)?;
        kept += times.as_ref().map_or(0, |&(_, bytes)| bytes);
        held.shrink(most - kept);
        Ok(Self {
            columns: columns.into(),
            layouts,
            times: times.map(|(times, _)| times),
            held,
        })
    }

    /// The most bytes that reading the columns of `file` takes, and what they then hold at the
    /// most, from the sizes of their sections alone: the layouts, and beside them one section at
    /// a time while it is parsed.
    #[must_use]
    pub fn opening<S: ByteSource>(file: &Container<S>) -> (u64, u64) {
        let (mut parsing, mut kept) = (0, 0);
        for name in names(file) {
            let sides = PAIRS.map(|scope| SectionNames::new(scope, name));
            kept += sides.iter().map(|names| framed(file, names)).sum::<u64>();
            let either = |names: &SectionNames| parsing_of(file, names);
            // Of the events, the statistics alone are kept: their layout is given back.
            let events = SectionNames::new(EVENTS, name);
            let events = framed(file, &events) + either(&events);
            parsing = sides.iter().map(either).fold(events.max(parsing), u64::max);
        }
        // The time of each event has no sum over its pair.
        let prefix = SectionNames::new(EVENTS, "").layout;
        let events = (file.entries().iter()).filter_map(|e| e.name.strip_prefix(&*prefix));
        for name in events {
            let sums = SectionNames::new(PAIRS[0], name);
            if file.get(&sums.layout).is_none() {
                let sides = scopes(true).map(|scope| SectionNames::new(scope, name));
                kept += sides.iter().map(|names| framed(file, names)).sum::<u64>();
                let one = sides.iter().map(|names| parsing_of(file, names));
                parsing = one.fold(parsing, u64::max);
            }
        }
        (kept + parsing, kept)
    }

    /// What the graph calls the weight of its edges, and the type of their times.
    #[must_use]
    pub fn names(&self) -> EdgeNames {
        let declared = self.columns.iter().find(|c| c.declared);
        EdgeNames {
            weight: declared.map(|c| c.name.clone()),
            time: self.times.as_ref().map(|times| times.ty),
        }
    }

    /// What the planner reads of each.
    #[must_use]
    pub fn columns(&self) -> &Arc<[PairColumn]> {
        &self.columns
    }

    /// Bytes they hold.
    #[must_use]
    pub fn held(&self) -> u64 {
        self.held.bytes()
    }

    /// The layout of the column `name` by the entries of the out-lists, or with `inn` of
    /// the in-lists.
    fn layout(&self, name: &str, inn: bool) -> Option<&ColumnLayout> {
        let at = self.columns.iter().position(|c| c.name == name)?;
        let (out, in_lists) = &self.layouts[at];
        if inn { in_lists.as_ref() } else { Some(out) }
    }
}

/// The scopes of the values of the pairs, or `of_events` of their events, by the entries of
/// the out- and of the in-lists.
const fn scopes(of_events: bool) -> [&'static str; 2] {
    if of_events {
        [EVENTS, "adjacency.in.event"]
    } else {
        PAIRS
    }
}

/// The names of the columns of `file` with a value per pair.
fn names<S: ByteSource>(file: &Container<S>) -> impl Iterator<Item = &str> {
    let prefix = SectionNames::new(PAIRS[0], "").layout;
    let entries = file.entries().iter();
    entries.filter_map(move |e| e.name.strip_prefix(&*prefix))
}

/// The bytes of `section` of `file` that are read whole; 0 for one that it does not hold, or
/// that is too large to be read.
fn section_bytes<S: ByteSource>(file: &Container<S>, section: &str) -> u64 {
    let bytes = file.get(section).map_or(0, |entry| entry.len);
    if bytes > MAX_LAYOUT_BYTES { 0 } else { bytes }
}

/// The most bytes that parsing the layout and the statistics of the column of these `names`
/// takes beside what they become: one of the two sections at a time. No reader has framed a
/// column yet: the count of nulls of each batch fits where that goes.
fn parsing_of<S: ByteSource>(file: &Container<S>, names: &SectionNames) -> u64 {
    let of = |section: &str| match section_bytes(file, section) {
        0 => 0,
        bytes => bytes + widen(SEGMENT_ALIGN) - 1,
    };
    of(&names.layout).max(of(&names.stats))
}

/// The bytes that the layout of the column of these `names` holds, with what a reader of the
/// column frames it with: at most the length of its section each.
fn framed<S: ByteSource>(file: &Container<S>, names: &SectionNames) -> u64 {
    match section_bytes(file, &names.layout) {
        0 => 0,
        bytes => 2 * bytes + widen(size_of::<ColumnLayout>()),
    }
}

/// How a graph was read, as the record of its out-adjacency says.
#[derive(Default)]
struct ReadWith {
    /// With `duplicates="sum"`.
    sums: bool,
    /// With `duplicates="collapse"`.
    collapses: bool,
    /// Its weight column.
    weight: Option<String>,
    /// Its time column.
    time: Option<String>,
}

impl ReadWith {
    fn of<S: ByteSource>(file: &Container<S>) -> Result<Self, ContainerError> {
        let mut record = file.provenance("adjacency.out.index")?.unwrap_or_default();
        Ok(Self {
            sums: (record.parameters.get("duplicates")).is_some_and(|d| d == "sum"),
            collapses: (record.parameters.get("duplicates")).is_some_and(|d| d == "collapse"),
            weight: record.parameters.remove("weight"),
            time: record.parameters.remove("time"),
        })
    }
}

/// What the statistics of a column of the pairs say.
struct Stated {
    ones: bool,
    refused: Option<BadWeights>,
}

impl Stated {
    /// Of column `name` of `file`, whose layout is `pairs`. What it may hold is decided on
    /// the values of the input, where the file keeps them, and not on their sums.
    fn of<S: ByteSource>(
        file: &Container<S>,
        name: &str,
        pairs: &ColumnLayout,
    ) -> Result<Self, RunError> {
        let sums = Statistics::of(file, &SectionNames::new(PAIRS[0], name), pairs)?;
        let ones = sums.ones;
        let events = SectionNames::new(EVENTS, name);
        let values = match file.get(&events.layout) {
            Some(_) => {
                let layout = layout(file, &events)?;
                Statistics::of(file, &events, &layout)?
            }
            None => sums,
        };
        let refused = values.bad();
        Ok(Self { ones, refused })
    }
}

/// The weights of a graph in figures, by which a person sees that a mark in them was read
/// wrongly.
#[derive(Clone, Debug, PartialEq)]
pub struct Total {
    /// The name of their column.
    pub name: String,
    /// Their sum, each edge once; `None` on an undirected graph that kept its loops, whose column
    /// holds the other edges twice.
    pub sum: Option<f64>,
    /// The smallest and the largest: of an edge, or of the edges summed into a pair.
    pub range: (f64, f64),
}

impl Total {
    /// Those of the weight column of the graph `file`, its layout and statistics read within
    /// `memory`; `None` without one, and for a graph without an edge.
    ///
    /// # Errors
    ///
    /// The source fails, a section is damaged, or `memory` does not hold what is read.
    pub fn of<S: ByteSource>(
        file: &Container<S>,
        memory: &Memory,
    ) -> Result<Option<Self>, RunError> {
        let mut record = file.graph_record()?.parameters;
        let Some(name) = record.remove("weight") else {
            return Ok(None);
        };
        let is = |key: &str, value: &str| record.get(key).is_some_and(|v| v == value);
        let scopes = [EVENTS, PAIRS[0]].map(|scope| SectionNames::new(scope, &name));
        let [events, pairs] = &scopes;
        let names = file.get(&events.layout).map_or(pairs, |_| events);
        if file.get(&names.layout).is_none() {
            return Ok(None);
        }
        let most = framed(file, names) + parsing_of(file, names);
        let held = memory.reserve(LAYOUTS, MemoryKind::Anonymous, most);
        let _held = held.map_err(MemoryError::from)?;
        let layout = layout(file, names)?;
        let found = Statistics::of(file, names, &layout)?;
        let edges = match (is("directed", "true"), is("counts.self_loops", "0")) {
            (true, _) => Some(1.0),
            (false, true) => Some(2.0),
            (false, false) => None,
        };
        Ok((layout.rows() > 0).then(|| Self {
            name,
            sum: edges.map(|edges| found.sum / edges),
            range: (found.min, found.max),
        }))
    }
}

/// The values of a column, by its statistics.
struct Statistics {
    /// Whether each is 1.
    ones: bool,
    min: f64,
    max: f64,
    sum: f64,
    /// The most that some of the values can add up to, or down to, in any order.
    most: f64,
    nan: bool,
}

impl Statistics {
    /// Those of the column of these `names` and this `layout`, of numbers.
    fn of<S: ByteSource>(
        file: &Container<S>,
        names: &SectionNames,
        layout: &ColumnLayout,
    ) -> Result<Self, RunError> {
        let stats = parsed(file, &names.stats, |b| ColumnStats::parse(b, layout))?;
        let at = |bytes: [u8; 32]| number(layout.ty(), &bytes).unwrap_or(f64::NAN);
        let range = stats.range.map(|(min, max)| (at(min), at(max)));
        let (min, max) = range.unwrap_or_default();
        let most = if min < 0.0 {
            count(layout.rows()) * max.max(-min)
        } else {
            stats.sum
        };
        let numbers = stats.null_count == 0 && stats.nan_count == 0;
        Ok(Self {
            ones: numbers && range.is_none_or(|r| r == (1.0, 1.0)),
            min,
            max,
            sum: stats.sum,
            most,
            nan: stats.nan_count > 0,
        })
    }

    /// What they hold that a weight may not be.
    fn bad(&self) -> Option<BadWeights> {
        if self.nan {
            Some(BadWeights::NaN)
        } else if self.min.is_infinite() || self.max.is_infinite() {
            Some(BadWeights::Infinite)
        } else if self.most > LARGEST {
            Some(BadWeights::TooLarge)
        } else if self.min < 0.0 {
            Some(BadWeights::Negative)
        } else if self.max > 0.0 && self.most < SMALLEST {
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
    parse: impl FnOnce(&[u8]) -> Result<T, ColumnError>,
) -> Result<T, RunError> {
    let section = file.section(name)?;
    if section.len() > MAX_LAYOUT_BYTES {
        return Err(ColumnError::TooLarge("a layout over 16 MiB").into());
    }
    let mut buffer = AlignedBuf::try_zeroed(index(section.len())).map_err(|_| {
        MemoryError::AllocationFailed {
            purpose: LAYOUTS,
            bytes: section.len(),
        }
    })?;
    (section.read_at(0, buffer.as_mut_slice())).map_err(ContainerError::from)?;
    Ok(parse(buffer.as_slice())?)
}

/// The layout of the column of these `names`.
fn layout<S: ByteSource>(
    file: &Container<S>,
    names: &SectionNames,
) -> Result<ColumnLayout, RunError> {
    parsed(file, &names.layout, ColumnLayout::parse)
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
    /// Where a run on `graph` reads the number of edges of a pair.
    pub(crate) fn edges(graph: &'a GraphFacts) -> Self {
        if graph.repeats {
            return Self::Events;
        }
        let counts = graph.hints.pairs.iter().find(|c| c.counts);
        Self::column(counts)
    }

    /// The values of `column`, where some pair has another than 1.
    fn column(column: Option<&'a PairColumn>) -> Self {
        (column.filter(|c| !c.ones)).map_or(Self::One, |c| Self::Column(&c.name))
    }

    /// Where a run of `call` on `graph` reads what a pair weighs.
    pub(crate) fn of(call: &'a Call, graph: &'a GraphFacts) -> Self {
        let Ok(needs) = call.needs(graph.directed) else {
            return Self::One;
        };
        if reads_column(&needs) {
            Self::column(named(call, &graph.hints.pairs))
        } else if needs.uses(Representation::Events) {
            Self::edges(graph)
        } else {
            Self::One
        }
    }

    /// Whether a run gives weights to a reader of these `needs`, of the projection of a
    /// directed graph or not.
    pub(crate) fn read_by(self, needs: &Needs, projection: bool) -> bool {
        weighs(needs) && (projection || self != Self::One)
    }
}

/// Why `call` cannot read the column of `graph` that it names: the graph has none, or its
/// statistics say that it has values that the call does not take ([`unfit`]).
pub(crate) fn refused(call: &Call, graph: &GraphFacts) -> Option<CannotRun> {
    call.args().column()?;
    let Some(column) = named(call, &graph.hints.pairs) else {
        return Some(CannotRun::NoProperty);
    };
    unfit(call, graph, column).map(CannotRun::BadWeights)
}

/// What `column` of `graph` holds that `call` does not take. One that weighs a pair by it takes
/// no value that a weight may not be. One that only adds the values up takes a negative one and
/// a small one too: with the others a sum is not finite, and says nothing of the rest.
fn unfit(call: &Call, graph: &GraphFacts, column: &PairColumn) -> Option<BadWeights> {
    let weighs = call.needs(graph.directed).is_ok_and(|n| weighs(&n));
    let sums = |bad: &BadWeights| matches!(bad, BadWeights::Negative | BadWeights::TooSmall);
    column.refused.filter(|bad| weighs || !sums(bad))
}

/// The names of the columns of the input that `graph` holds and `call` can read in place of
/// the one that it names, the nearest to that name first.
pub(crate) fn others(call: &Call, graph: &GraphFacts) -> Vec<String> {
    let asked = call.args().column().unwrap_or_default();
    let columns = graph.hints.pairs.iter();
    let mut names: Vec<String> = columns
        .filter(|c| !c.counts && unfit(call, graph, c).is_none())
        .map(|c| c.name.clone())
        .collect();
    names.sort_by_cached_key(|name| crate::nearest::distance(asked, name));
    names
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
        None if call.needs(directed).is_ok_and(counts) && ReadWith::of(file)?.sums => COUNTS,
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

/// Whether a reader of these `needs` reads the column that its call names.
fn reads_column(needs: &Needs) -> bool {
    needs.uses(Representation::Property) || needs.uses(Representation::Values)
}

/// Whether a reader of these `needs` weighs a pair by more than its being there: it holds
/// a weight per entry.
pub(crate) fn weighs(needs: &Needs) -> bool {
    needs.uses(Representation::Events) || needs.uses(Representation::Property)
}

/// Whether a reader of these `needs` reads what a pair weighs, held or not.
pub(crate) fn reads(needs: &Needs) -> bool {
    weighs(needs) || needs.uses(Representation::Values) || needs.uses(Representation::EdgeCounts)
}

/// The purpose of the weights, as the entries that weigh declare it.
pub(crate) const WEIGHTS: &str = "pair weights";

/// The purpose of the columns' layouts.
const LAYOUTS: &str = "weight columns";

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
pub(crate) const READER_BYTES: u64 = COLUMN_READ_BYTES + PIECE_BYTES;

/// The most that the tasks which read the weights hold at once beside them, on `threads`
/// threads: a reader of the column, if one holds them, also for a kernel that reads them
/// itself; on a projection one for each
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

/// The weights of the pairs of a graph file, for a run that reads them as `weighs` says, and
/// their numbers of edges as `edges` says.
pub(crate) struct Weights<'a, S: ByteSource> {
    lists: &'a FileAdjacency<'a, S>,
    weighs: Weighs<'a>,
    edges: Weighs<'a>,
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
    /// Those of the graph file of `lists` for a reader of these `needs`, which reads the
    /// weights and the numbers of edges as the two say, held in `memory`.
    ///
    /// # Errors
    ///
    /// [`RunError::Stored`] for a damaged column; [`Error::Invalid`] when each pair weighs 1
    /// by the facts of the plan ([`Hints::pairs`](crate::hints::Hints)) and not by the file.
    pub(crate) fn of(
        lists: &'a FileAdjacency<'a, S>,
        [weighs, edges]: [Weighs<'a>; 2],
        (needs, shape): (&Needs, Shape),
        memory: &'a Memory,
    ) -> Result<Self, RunError> {
        if needs.reads_pairs() {
            // The columns of the result are those of the plan.
            let held = lists
                .pairs
                .map(|p| (p.columns.iter().any(|c| c.declared), p.times.is_some()));
            if held.unwrap_or_default() != (shape.weight, shape.time) {
                return Err(Error::Invalid("a plan of other columns of a pair").into());
            }
        }
        if edges == Weighs::One && needs.counts_edges() {
            let counted = match lists.pairs {
                Some(pairs) => pairs.columns.iter().any(|c| c.counts && !c.ones),
                None => ReadWith::of(lists.file)?.sums,
            };
            if lists.index.has_events() || counted {
                return Err(Error::Invalid("a plan without the edges of a pair").into());
            }
        }
        Ok(Self {
            lists,
            weighs,
            edges,
            memory,
        })
    }

    /// What `from` says of the `entries` entries of the out-lists, or with `inn` of the
    /// in-lists.
    fn side(&self, from: Weighs<'_>, inn: bool, entries: u64) -> Result<Side<'_, S>, RunError> {
        let at = usize::from(inn);
        let missing = Error::Invalid("no weights beside the lists");
        let (side, rows) = match from {
            Weighs::One => return Ok(Side::One),
            Weighs::Events => {
                let events = self.lists.events[at].ok_or(missing)?;
                if !events.has_places() {
                    events.check().map_err(Error::Format)?;
                }
                (Side::Events(events), events.entries())
            }
            Weighs::Column(name) => {
                let names = SectionNames::new(PAIRS[at], name);
                let section = self.lists.file.section(&names.column)?;
                let layout = self.lists.pairs.and_then(|pairs| pairs.layout(name, inn));
                let layout = layout.ok_or(missing)?;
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

    /// What a kernel of these `needs` gets beside the out-lists, whose index is `out`, and
    /// beside the in-lists that it reads, whose index is `inn`.
    ///
    /// # Errors
    ///
    /// [`RunError::Kernel`] when they do not fit the memory; [`RunError::Stored`] for a
    /// damaged column.
    pub(crate) fn beside(
        &self,
        needs: &Needs,
        out: &AdjacencyIndex,
        inn: Option<&AdjacencyIndex>,
    ) -> Result<Beside<'_, S>, RunError> {
        if !weighs(needs) {
            let read = |from, lists: Option<&AdjacencyIndex>, inn| {
                let values = |lists: &AdjacencyIndex| {
                    let side = self.side(from, inn, lists.entries())?;
                    let memory = self.memory;
                    Ok::<_, RunError>(Values { side, memory })
                };
                lists.map(values).transpose()
            };
            let of =
                |from| Ok::<_, RunError>([read(from, Some(out), false)?, read(from, inn, true)?]);
            let counts = needs.uses(Representation::EdgeCounts) && self.edges != Weighs::One;
            return Ok(Beside::Read {
                values: match needs.uses(Representation::Values) {
                    true => of(self.weighs)?,
                    false => [None, None],
                },
                edges: if counts {
                    of(self.edges)?
                } else {
                    [None, None]
                },
            });
        }
        let inn = inn.map(|inn| self.of_entries(true, inn)).transpose()?;
        let out = self.of_entries(false, out)?;
        Ok(Beside::Held([out, inn.flatten()]))
    }

    /// What the rows of a query of these `needs` say of the entries of the out-lists, or with
    /// `inn` of the in-lists, which are as many.
    ///
    /// # Errors
    ///
    /// [`RunError::Stored`] for a damaged column.
    pub(crate) fn pairs(
        &self,
        needs: &Needs,
        inn: bool,
        entries: u64,
    ) -> Result<Pairs<'_, S>, RunError> {
        let values = |from| {
            let side = self.side(from, inn, entries)?;
            let memory = self.memory;
            Ok::<_, RunError>(Values { side, memory })
        };
        let whole = |pairs: &'a PairColumns| {
            let weight = pairs.columns.iter().find(|c| c.declared);
            let weight = weight
                .map(|c| values(Weighs::column(Some(c))))
                .transpose()?;
            let times = pairs.times.as_ref();
            let times = times.map(|t| self.times(t, inn, entries)).transpose()?;
            Ok::<_, RunError>((weight, times))
        };
        let (weight, times) = match self.lists.pairs.filter(|_| needs.reads_pairs()) {
            Some(pairs) => whole(pairs)?,
            None => (None, None),
        };
        Ok(Pairs {
            edges: (self.edges != Weighs::One && needs.counts_edges())
                .then(|| values(self.edges))
                .transpose()?,
            weight,
            times,
        })
    }

    /// The times of the `entries` entries of the out-lists, or with `inn` of the in-lists.
    fn times(
        &self,
        times: &'a TimeColumns,
        inn: bool,
        entries: u64,
    ) -> Result<PairTimes<'_, S>, RunError> {
        let at = usize::from(inn);
        let events = self.lists.events[at].filter(|_| times.of_events);
        let rows = events.map_or(entries, AdjacencyEvents::events);
        let mut columns = Vec::with_capacity(2);
        for (name, layout) in times.names.iter().zip(&times.layouts[at]) {
            if layout.rows() != rows {
                return Err(Error::Invalid("times: not one per edge").into());
            }
            let names = SectionNames::new(scopes(times.of_events)[at], name);
            let section = self.lists.file.section(&names.column)?;
            columns.push(ColumnReader::open(layout, section)?);
        }
        if columns.is_empty() {
            return Err(Error::Invalid("no times beside the lists").into());
        }
        Ok(PairTimes {
            columns,
            events,
            memory: self.memory,
        })
    }

    /// The weight of each entry of the out-lists, or with `inn` of the in-lists, whose
    /// index is `lists`; `None` when each is 1.
    fn of_entries(&self, inn: bool, lists: &AdjacencyIndex) -> Result<Option<Held>, RunError> {
        if self.weighs == Weighs::One {
            return Ok(None);
        }
        let entries = index(lists.entries());
        let side = self.side(self.weighs, inn, lists.entries())?;
        if let Side::Events(events) = side {
            // `side` checked them.
            let counts = |range: Range<usize>| {
                let counts = events.multiplicities_from(widen(range.start));
                counts.expect("checked events").map(count)
            };
            let values = NodeArray::try_from_chunks(self.memory, WEIGHTS, entries, counts)?;
            let extent = None;
            return Ok(Some(Held { values, extent }));
        }
        let mut values = zeros(entries, self.memory)?;
        let tasks = entries.div_ceil(GRAIN.get());
        let cuts = (0..=tasks).map(|t| (t * GRAIN.get()).min(entries));
        let cuts = cuts.collect::<Vec<_>>();
        let extent = in_pieces(one_segment_mut(&mut values)?, &cuts, |task, out| {
            side.read(widen(task * GRAIN.get()), out, self.memory)
        })?;
        Ok(Some(Held { values, extent }))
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
    ) -> Result<Beside<'_, S>, RunError> {
        let out = (out, self.side(self.weighs, false, out.index().entries())?);
        let inn = (inn, self.side(self.weighs, true, inn.index().entries())?);
        let mut values = zeros(index(both.entries()), self.memory)?;
        // The nodes of a task start at this one, and end where those of the next start.
        let first = |task: usize| {
            let v = widen(task) * MERGE_GRAIN;
            u32::try_from(v).map_or(both.nodes(), |v| v.min(both.nodes()))
        };
        let tasks = u64::from(both.nodes()).div_ceil(MERGE_GRAIN);
        let cuts = (0..=index(tasks)).map(first);
        let cuts = cuts.map(|v| index(both.entry_offset(NodeId::new(v)).get()));
        let cuts = cuts.collect::<Vec<_>>();
        let extent = in_pieces(one_segment_mut(&mut values)?, &cuts, |task, values| {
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
        let ones = extent.is_some_and(|e| e.min >= 1.0 && e.max <= 1.0);
        let held = Held { values, extent };
        Ok(Beside::Held([(!ones).then_some(held), None]))
    }
}

/// A weight per entry of some lists.
pub(crate) struct Held {
    values: NodeArray<f64>,
    /// What they reach, found as they were written; `None` if a kernel has to find it, or a
    /// value that it refuses.
    extent: Option<Extent>,
}

/// What a kernel gets beside its lists.
#[allow(
    clippy::large_enum_variant,
    reason = "a run makes one; 32-bit sizes differ less"
)]
pub(crate) enum Beside<'a, S> {
    /// A weight per entry of its lists, and of the in-lists beside them; `None` where each
    /// is 1, or where it reads none.
    Held([Option<Held>; 2]),
    /// The values of the entries of both and their numbers of edges, which it reads as it goes
    /// on.
    Read {
        values: [Option<Values<'a, S>>; 2],
        edges: [Option<Values<'a, S>>; 2],
    },
}

impl<S: ByteSource + Sync> Beside<'_, S> {
    /// None.
    pub(crate) const NONE: Self = Self::Held([None, None]);

    /// `lanes`, with them.
    pub(crate) fn on<'p, 's, 'g, L: Source>(
        &'p self,
        lanes: KernelInput<'p, 's, 'g, L>,
    ) -> KernelInput<'p, 's, 'g, L> {
        match self {
            Self::Held(held) => {
                let held = held.each_ref().map(Option::as_ref);
                let values = held.map(|h| h.map(|h| &h.values));
                let extents = held.map(|h| h.and_then(|h| h.extent));
                lanes.weighted(values).with_extents(extents)
            }
            Self::Read { values, edges } => lanes
                .valued(values.each_ref().map(|v| v.as_ref().map(|v| v as _)))
                .counted(edges.each_ref().map(|v| v.as_ref().map(|v| v as _))),
        }
    }
}

/// The weights of the entries of the out- or of the in-lists, read within [`READER_BYTES`]
/// of `memory` for each reader.
pub(crate) struct Values<'a, S> {
    side: Side<'a, S>,
    memory: &'a Memory,
}

impl<S> fmt::Debug for Values<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Values").finish_non_exhaustive()
    }
}

impl<S: ByteSource + Sync> EntryValues<f64> for Values<'_, S> {
    fn read(&self, first: u64, out: &mut [f64]) -> Result<(), Error> {
        self.side.read(first, out, self.memory).map_err(unread)
    }
}

impl<S: ByteSource + Sync> EntryValues<u64> for Values<'_, S> {
    fn read(&self, first: u64, out: &mut [u64]) -> Result<(), Error> {
        self.side.counts(first, out, self.memory).map_err(unread)
    }
}

/// What the rows of a query say of the entries of some lists.
pub(crate) struct Pairs<'a, S> {
    edges: Option<Values<'a, S>>,
    weight: Option<Values<'a, S>>,
    times: Option<PairTimes<'a, S>>,
}

impl<S: ByteSource + Sync> Pairs<'_, S> {
    /// They, as a query reads them.
    pub(crate) fn values(&self) -> PairValues<'_> {
        PairValues {
            edges: self.edges.as_ref().map(|v| v as _),
            weight: self.weight.as_ref().map(|v| v as _),
            times: self.times.as_ref().map(|v| v as _),
        }
    }
}

/// The first and the last time of the edges of each entry of some lists.
struct PairTimes<'a, S> {
    /// The two of a pair, or one that has both.
    columns: Vec<ColumnReader<'a, Section<'a, S>>>,
    /// Where the events of each entry are, whose times the column has; `None` where it has a
    /// time for each entry.
    events: Option<&'a AdjacencyEvents<'a>>,
    memory: &'a Memory,
}

impl<S> fmt::Debug for PairTimes<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairTimes").finish_non_exhaustive()
    }
}

/// Entries, and events, whose times are read at once.
const TIMES: usize = 256;

impl<S: ByteSource + Sync> EntryValues<[i64; 2]> for PairTimes<'_, S> {
    fn read(&self, first: u64, out: &mut [[i64; 2]]) -> Result<(), Error> {
        let mut read = || {
            let _reader = reader(self.memory)?;
            for (at, out) in (first..).step_by(TIMES).zip(out.chunks_mut(TIMES)) {
                match self.events {
                    Some(events) => self.of_events(events, at, out)?,
                    None => self.of_pairs(at, out)?,
                }
            }
            Ok(())
        };
        read().map_err(unread)
    }
}

impl<S: ByteSource> PairTimes<'_, S> {
    /// Those of at most [`TIMES`] entries from `first` on, of the columns of the pairs.
    fn of_pairs(&self, first: u64, out: &mut [[i64; 2]]) -> Result<(), RunError> {
        let mut times = [0; TIMES];
        let times = &mut times[..out.len()];
        let last = self.columns.len() - 1;
        for (end, column) in [(0, &self.columns[0]), (1, &self.columns[last])] {
            if end == 0 || last > 0 {
                column.read(first, times)?;
            }
            for (out, &time) in out.iter_mut().zip(&*times) {
                out[end] = time;
            }
        }
        Ok(())
    }

    /// Those of at most [`TIMES`] entries from `first` on, of the times of their `events`.
    fn of_events(
        &self,
        events: &AdjacencyEvents<'_>,
        first: u64,
        out: &mut [[i64; 2]],
    ) -> Result<(), RunError> {
        let mut offsets = [0; TIMES + 1];
        let offsets = &mut offsets[..=out.len()];
        events.offsets(first, offsets).map_err(Error::Format)?;
        let mut times = [0; TIMES];
        // The events read and not used.
        let mut left: &[i64] = &[];
        let mut next = offsets[0];
        for (out, range) in out.iter_mut().zip(offsets.windows(2)) {
            let mut more = range[1] - range[0];
            *out = [i64::MAX, i64::MIN];
            while more > 0 {
                if left.is_empty() {
                    let len = index((offsets[offsets.len() - 1] - next).min(widen(TIMES)));
                    self.columns[0].read(next, &mut times[..len])?;
                    next += widen(len);
                    left = &times[..len];
                }
                let (these, others) = left.split_at(left.len().min(index(more)));
                for &time in these {
                    *out = [out[0].min(time), out[1].max(time)];
                }
                more -= widen(these.len());
                left = others;
            }
        }
        Ok(())
    }
}

/// The error of a kernel that reads values as its scan goes on.
fn unread(e: RunError) -> Error {
    match e {
        RunError::Kernel(e) => e,
        RunError::Stored(ContainerError::Read(e)) => Error::Read(e),
        _ => Error::Invalid("the values of the entries do not read"),
    }
}

impl<S: ByteSource> Side<'_, S> {
    /// Writes the numbers of edges of the entries from `first` on to `out`; a column's are read
    /// within [`READER_BYTES`] of `memory`.
    fn counts(&self, first: u64, out: &mut [u64], memory: &Memory) -> Result<(), RunError> {
        match self {
            Self::One => out.fill(1),
            Self::Events(events) if events.has_places() => {
                let mut offsets = [0; TIMES + 1];
                for (at, out) in (first..).step_by(TIMES).zip(out.chunks_mut(TIMES)) {
                    let offsets = &mut offsets[..=out.len()];
                    events.offsets(at, offsets).map_err(Error::Format)?;
                    for (count, range) in out.iter_mut().zip(offsets.windows(2)) {
                        *count = range[1] - range[0];
                    }
                }
            }
            Self::Events(events) => {
                let counts = events.multiplicities_from(first).map_err(Error::Format)?;
                for (count, edges) in out.iter_mut().zip(counts) {
                    *count = edges;
                }
            }
            Self::Column(_, column) => {
                let _reader = reader(memory)?;
                column.read(first, out)?;
            }
        }
        Ok(())
    }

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
                let _reader = reader(memory)?;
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

/// What a reader of a column holds.
fn reader(memory: &Memory) -> Result<Reservation, MemoryError> {
    let held = memory.reserve(PURPOSE, MemoryKind::Anonymous, COLUMN_READ_BYTES);
    held.map_err(MemoryError::from)
}

/// The lists of some nodes in one direction, read in order with their weights.
struct Direction<'a, S> {
    lists: &'a Adjacency<'a>,
    side: &'a Side<'a, S>,
    memory: &'a Memory,
    /// The list of a node in its first `degree` entries. It is not cut to them: a buffer
    /// that keeps its length is allocated and reserved again for a longer list only.
    list: Vec<u32>,
    degree: usize,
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
            degree: 0,
            held: Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous),
            piece: NodeArray::try_from_fn(memory, PURPOSE, piece, |_| 0.0)?,
            at: piece,
            left: first..end,
        })
    }

    /// Decodes the list of `v`.
    fn decode(&mut self, v: u32) -> Result<(), RunError> {
        let decoded = (self.lists).neighbors(NodeId::new(v), &mut self.list, &mut self.held);
        self.degree = decoded.map_err(list_error)?.len();
        Ok(())
    }

    /// Entry `i` of the list decoded.
    fn entry(&self, i: usize) -> Option<u32> {
        self.list[..self.degree].get(i).copied()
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
        let (s, t) = (a.entry(p), b.entry(q));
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

/// Calls `f(i, values[cuts[i]..cuts[i + 1]])` for each `i`, in parallel, to write them; the
/// first error in their order. Gives the extent of what it wrote, if it has one.
fn in_pieces(
    values: &mut [f64],
    cuts: &[usize],
    f: impl Fn(usize, &mut [f64]) -> Result<(), RunError> + Sync,
) -> Result<Option<Extent>, RunError> {
    let failed = Mutex::new(None);
    let extent = Mutex::new(Some(Extent::EMPTY));
    par::for_each_range_mut(values, cuts, NonZeroUsize::MIN, |i, piece| {
        if let Err(e) = f(i, piece) {
            let mut failed = failed.lock().unwrap_or_else(PoisonError::into_inner);
            if failed.as_ref().is_none_or(|(first, _)| i < *first) {
                *failed = Some((i, e));
            }
            return;
        }
        // Read here, while the piece is in the cache of the worker that wrote it.
        let piece = Extent::of(piece);
        let mut extent = extent.lock().unwrap_or_else(PoisonError::into_inner);
        *extent = extent.and_then(|all| Some(all.join(piece?)));
    });
    match failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
        Some((_, e)) => Err(e),
        None => Ok(extent.into_inner().unwrap_or_else(PoisonError::into_inner)),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use everygraph_core::{Budget, InsufficientBudget, MemoryAccountant, MemorySource};
    use everygraph_format::adjacency::encode;

    use super::*;

    /// A budget that counts the reservations made in it.
    struct Counting {
        budget: Budget,
        reservations: AtomicUsize,
    }

    impl MemoryAccountant for Counting {
        fn try_reserve(
            &self,
            purpose: &'static str,
            kind: MemoryKind,
            bytes: u64,
        ) -> Result<(), InsufficientBudget> {
            self.reservations.fetch_add(1, Relaxed);
            self.budget.try_reserve(purpose, kind, bytes)
        }

        fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
            self.budget.release(purpose, kind, bytes);
        }

        fn available(&self) -> u64 {
            self.budget.available()
        }
    }

    /// The weights' extent is that of all the pieces, each read once it is written; a bad
    /// value leaves it to the kernel, which names the value.
    #[test]
    fn the_extent_of_the_weights_is_found_as_they_are_written() {
        let found = |values: &[f64]| {
            let mut held = zeros(values.len(), &Memory::unlimited()).unwrap();
            let written = one_segment_mut(&mut held).unwrap();
            in_pieces(written, &[0, 2, 2, 5], |piece, out| {
                let first = [0, 2, 2][piece];
                out.copy_from_slice(&values[first..first + out.len()]);
                Ok(())
            })
            .unwrap()
        };
        let extent = found(&[3.0, 0.5, 7.0, 0.0, 2.0]).unwrap();
        assert_eq!([extent.min, extent.least, extent.max], [0.0, 0.5, 7.0]);
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(found(&[bad, 1.0, 1.0, 1.0, 1.0]), None);
            assert_eq!(found(&[1.0, 1.0, 1.0, 1.0, bad]), None);
        }
    }

    /// A task makes a reservation for a list longer than each before it, and for no other;
    /// after each list, a long one after short ones too, the ledger holds what the buffers
    /// can hold.
    #[test]
    fn a_task_reserves_again_only_for_a_longer_list() {
        let degrees = [3_u32, 1, 2, 3, 0, 1, 500, 2, 0, 499, 500, 1, 700, 4, 700];
        let mut offsets = vec![0_u64];
        for d in degrees {
            offsets.push(offsets[offsets.len() - 1] + u64::from(d));
        }
        let nodes = 1000 - 15;
        offsets.extend([offsets[15]; 1000 - 15]);
        let targets: Vec<u32> = degrees.iter().flat_map(|&d| nodes - d..nodes).collect();
        let encoded = encode(&offsets, &targets).unwrap();
        let index = encoded.index;
        let lists = Adjacency::new(&index, &encoded.data).unwrap();

        let ledger = Arc::new(Counting {
            budget: Budget::unlimited(),
            reservations: AtomicUsize::new(0),
        });
        let memory = Memory::new(Arc::clone(&ledger) as Arc<dyn MemoryAccountant>);
        let side = (&lists, Side::<MemorySource>::One);
        let mut task = Direction::of(&side, [0, 1000], &memory).unwrap();
        let (piece, before) = (ledger.budget.used(), ledger.reservations.load(Relaxed));
        let mut longest = Vec::new();
        for (v, d) in (0..).zip(degrees) {
            task.decode(v).unwrap();
            let list: Vec<u32> = (0..).map_while(|i| task.entry(i)).collect();
            assert_eq!(list, (nodes - d..nodes).collect::<Vec<_>>(), "node {v}");
            if d > longest.last().copied().unwrap_or(0) {
                longest.push(d);
            }
            assert_eq!(
                ledger.reservations.load(Relaxed) - before,
                longest.len(),
                "node {v}"
            );
            let buffer = widen(task.list.capacity() * size_of::<u32>());
            assert_eq!(ledger.budget.used() - piece, buffer, "node {v}");
        }
        assert_eq!(longest, [3, 500, 700]);
        drop(task);
        assert_eq!(ledger.budget.used(), 0);
    }
}
