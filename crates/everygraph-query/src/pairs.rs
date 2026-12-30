// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `common_neighbors` and `edges_between` (`docs/api-sketch.md` § 3.2).

use std::ops::ControlFlow;

use everygraph_core::{Memory, SegVec, usize_of, widen};
use everygraph_kernels::edge_map::{Error, Source, one_segment, one_segment_mut};
use everygraph_kernels::operation::{
    self, Arg, Args, Asked, Bytes, Column, ColumnSpec, Counts, Cut, Deadline, Entry, First, Holder,
    Needs, Output, Param, QueryInput, Representation, ResultColumnType, Returns, Schema, Shape,
    Truncated, Usage, Work, kind,
};

use crate::entries::{self, LIMIT, LIMIT_OF_PAIRS};
use crate::graph::Has;
use crate::rows::{EdgeRows, Most, ROWS};
use crate::{Direction, QueryGraph, Reader, rows_of};

/// `common_neighbors(a, b)`: `neighbor`, `edges_a`, `edges_b`.
#[derive(Debug)]
pub struct Common {
    /// The common neighbours, in graph order.
    pub neighbor: SegVec<u32>,
    /// The events joining each to `a`, both directions.
    pub edges_a: SegVec<u64>,
    /// The events joining each to `b`, both directions.
    pub edges_b: SegVec<u64>,
    /// Whether, and how, the result was cut short.
    pub truncated: Option<Truncated>,
}

impl<S: Source> Reader<'_, '_, S> {
    /// The neighbours that `a` and `b` share in the undirected projection, in graph
    /// order, at most `limit`; never `a` or `b` themselves. The nodes of the shorter list are
    /// looked up in the longer one; or, when their own lists have fewer entries than it, the
    /// node of the longer one in each of theirs: a hub is not read for nodes of few neighbours.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a node that is not below the number of nodes, a `limit` of 0,
    /// and a directed graph without in-lists; those of the lists and of the memory.
    pub fn common_neighbors(&mut self, a: u32, b: u32, limit: u64) -> Result<Common, Error> {
        let k = rows_of(limit)?;
        let g = self.graph;
        let (a, b) = (g.node(a)?, g.node(b)?);
        let direction = g.lists(Direction::Both)?;
        let (short, long, swapped) = if g.degree(b, direction) < g.degree(a, direction) {
            (b, a, true)
        } else {
            (a, b, false)
        };
        let few = g.degree(short, direction);
        let rows = u64::from(few).min(limit);
        let memory = self.memory.clone();
        let mut near = column_of(&memory, usize_of(few))?;
        let mut events: SegVec<u64> = column_of(&memory, usize_of(few))?;
        self.gather(
            short,
            direction,
            (Has::default(), usize::MAX),
            |u, value| {
                // Neither of the two is a neighbour that they share.
                if u != a && u != b {
                    near.try_push(u)?;
                    events.try_push(value.edges)?;
                }
                Ok(())
            },
        )?;
        let near = one_segment(&near)?;
        let mut shared: SegVec<u64> = SegVec::new(&memory, ROWS);
        shared.try_resize(near.len(), 0)?;
        if g.by_each(near, long, direction) {
            // An entry of the hub in the list of `u` is one of `u` in the hub's.
            for (i, &u) in near.iter().enumerate() {
                self.search(u, direction, &[long], Has::default(), |_, value| {
                    shared[i] += value.edges;
                    Ok(ControlFlow::Continue(()))
                })?;
            }
        } else {
            self.search(long, direction, near, Has::default(), |i, value| {
                shared[i] += value.edges;
                Ok(ControlFlow::Continue(()))
            })?;
        }
        let rows = usize::try_from(rows).unwrap_or(usize::MAX);
        let mut out = Common {
            neighbor: column_of(&memory, rows)?,
            edges_a: column_of(&memory, rows)?,
            edges_b: column_of(&memory, rows)?,
            truncated: None,
        };
        for (i, &u) in near.iter().enumerate().filter(|&(i, _)| shared[i] > 0) {
            if out.neighbor.len() == k {
                out.truncated = Some(Truncated {
                    by: Cut::Limit,
                    limit,
                    rows: limit,
                    reached: None,
                    total: None,
                });
                break;
            }
            let (of_a, of_b) = if swapped {
                (shared[i], events[i])
            } else {
                (events[i], shared[i])
            };
            out.neighbor.try_push(u)?;
            out.edges_a.try_push(of_a)?;
            out.edges_b.try_push(of_b)?;
        }
        Ok(out)
    }

    /// The pairs with one end in `a` and the other in `b`: one row per pair, as stored
    /// on a directed graph (`source → target`), once with `source ≤ target` on an
    /// undirected one; a kept loop at `v` when `v` is in both sets. By `source`, then
    /// `target`, at most `limit`: those with the highest weight, or without one the most edges.
    /// A node that the graph does not have ([`Asked::UNKNOWN`]) is in
    /// no pair. `deadline` is asked between nodes.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a node that is not below the number of nodes and a `limit` of 0;
    /// those of the lists and of the memory.
    pub fn edges_between(
        &mut self,
        a: &[u32],
        b: &[u32],
        limit: u64,
        deadline: &dyn Deadline,
    ) -> Result<EdgeRows, Error> {
        let mut out = self.rows();
        self.edges_between_into([a, b], limit, deadline, &mut out)?;
        Ok(out)
    }

    /// [`edges_between`](Self::edges_between) into `out`, whose rows it replaces.
    pub(crate) fn edges_between_into(
        &mut self,
        [a, b]: [&[u32]; 2],
        limit: u64,
        deadline: &dyn Deadline,
        out: &mut EdgeRows,
    ) -> Result<(), Error> {
        let most = rows_of(limit)?;
        let g = self.graph;
        let memory = self.memory.clone();
        let either = sorted(&memory, a, b)?;
        let (a, b) = (sorted(&memory, a, &[])?, sorted(&memory, b, &[])?);
        let (a, b, either) = (one_segment(&a)?, one_segment(&b)?, one_segment(&either)?);
        let mut rows = 0_u64;
        for &v in either {
            let degree = u64::from(g.degree(g.node(v)?, Direction::Out));
            rows = rows.saturating_add(degree.min(widen(either.len())));
        }
        let left = rows.min(limit);
        let (all, part) = (rows, rows);
        out.begin(Most { all, left, part }, most, g.alike(Direction::Out))?;
        let has = |set: &[u32], v: u32| set.binary_search(&v).is_ok();
        let mut stopped = false;
        for &u in either {
            stopped = deadline.passed();
            if stopped {
                break;
            }
            let others = match (has(a, u), has(b, u)) {
                (true, true) => either,
                (true, false) => b,
                _ => a,
            };
            // A pair of an undirected graph is in two lists: it is taken from its first node's.
            let from = match g.is_directed() {
                true => 0,
                false => others.partition_point(|&t| t < u),
            };
            let others = &others[from..];
            self.search(u, Direction::Out, others, g.has(), |i, value| {
                out.push(u, others[i], value)?;
                Ok(ControlFlow::Continue(()))
            })?;
        }
        let cut = out.end_part()?;
        let count = out.finish()?;
        out.truncated = cut.then(|| Truncated {
            by: Cut::Limit,
            limit,
            rows: count.left,
            reached: None,
            total: (!stopped).then_some(count.all),
        });
        Ok(())
    }
}

/// The nodes of `one` and of `other` that the graph can have, sorted, each once.
fn sorted(memory: &Memory, one: &[u32], other: &[u32]) -> Result<SegVec<u32>, Error> {
    let mut set = SegVec::new(memory, "query sets");
    set.try_reserve(one.len() + other.len())?;
    set.try_extend_from_slice(one)?;
    set.try_extend_from_slice(other)?;
    let s = one_segment_mut(&mut set)?;
    s.sort_unstable();
    let mut len = 0;
    for i in 0..s.len() {
        if s[i] != Asked::UNKNOWN && (len == 0 || s[i] != s[len - 1]) {
            s[len] = s[i];
            len += 1;
        }
    }
    set.truncate(len);
    Ok(set)
}

/// An empty column with room for `rows` rows.
fn column_of<T: Copy>(memory: &Memory, rows: usize) -> Result<SegVec<T>, Error> {
    let mut column = SegVec::new(memory, ROWS);
    column.try_reserve(rows)?;
    Ok(column)
}

static TWO_NODES: [Param; 3] = [
    Param::node("a", "a node"),
    Param::node("b", "the other node"),
    LIMIT,
];
const ONE: Arg<kind::Node> = Arg::new(&TWO_NODES, "a");
const OTHER: Arg<kind::Node> = Arg::new(&TWO_NODES, "b");
const COMMON_MOST: Arg<kind::Int> = Arg::new(&TWO_NODES, "limit");

static COMMON_COLUMNS: [ColumnSpec; 3] = [
    ColumnSpec::new(
        "neighbor",
        ResultColumnType::Node,
        "a neighbour of both nodes",
    ),
    ColumnSpec::new(
        "edges_a",
        ResultColumnType::U64,
        "the edges between it and the first, in either direction",
    ),
    ColumnSpec::new(
        "edges_b",
        ResultColumnType::U64,
        "the edges between it and the second, in either direction",
    ),
];

pub(crate) static COMMON_NEIGHBORS: Entry = Entry::query(
    "common_neighbors",
    "The neighbours that two nodes share, in either direction",
    Returns::Fixed(entries::rows(&COMMON_COLUMNS, First::Order("neighbor"))),
    common_work,
    common_run,
)
.params(&TWO_NODES)
.needs(|_, directed| {
    let counted = (Needs::OUT.of_nodes()).with(Representation::EdgeCounts, Usage::Reads);
    Ok(if directed {
        counted.with(Representation::InLists, Usage::Needs)
    } else {
        counted
    })
});

fn common_work(args: &Args, counts: &Counts) -> Work {
    // The shorter of the lists has half of their entries at the most.
    let few = counts.entries / 2;
    let rows = few.min(args.get(COMMON_MOST).unsigned_abs());
    // A neighbour, its edges with the one node and with the other; a row has the same.
    let bytes = |entries: u64| Bytes::fixed(entries.saturating_mul(4 + 8 + 8));
    let holders = vec![
        Holder::upper("shorter list", bytes(few)),
        Holder::upper(operation::ROWS, bytes(rows)),
    ];
    entries::work("look up the shorter list in the longer", holders)
}

fn common_run(args: &Args, input: &QueryInput<'_>, memory: &Memory) -> Result<Output, Error> {
    let graph = QueryGraph::of(input)?;
    let limit = args.get(COMMON_MOST).unsigned_abs();
    let common = (graph.reader(memory)?).common_neighbors(args.get(ONE), args.get(OTHER), limit)?;
    Ok(Output {
        truncated: common.truncated,
        ..Output::columns(vec![
            ("neighbor", Column::Node(common.neighbor.into())),
            ("edges_a", Column::U64(common.edges_a.into())),
            ("edges_b", Column::U64(common.edges_b.into())),
        ])
    })
}

static TWO_SETS: [Param; 3] = [
    Param::asked("a", "a node, or a set of nodes"),
    Param::asked("b", "the other node, or the other set"),
    LIMIT_OF_PAIRS,
];
const SET: Arg<kind::Asked> = Arg::new(&TWO_SETS, "a");
const OTHER_SET: Arg<kind::Asked> = Arg::new(&TWO_SETS, "b");
const BETWEEN_MOST: Arg<kind::Int> = Arg::new(&TWO_SETS, "limit");

const FROM: ColumnSpec = ColumnSpec::new("source", ResultColumnType::Node, "the pair's first node");
const TO: ColumnSpec = ColumnSpec::new("target", ResultColumnType::Node, "its second node");
static BETWEEN: [ColumnSpec; 5] = entries::with_edges([FROM, TO], false);
static BETWEEN_WEIGHTED: [ColumnSpec; 6] = entries::with_weight([FROM, TO], false);

pub(crate) static EDGES_BETWEEN: Entry = Entry::query(
    "edges_between",
    "The edges that join two nodes, or two sets of nodes",
    Returns::Of(between_result),
    between_work,
    between_run,
)
.params(&TWO_SETS)
.needs(|_, _| Ok(entries::needs(Direction::Out, false)));

fn between_result(_: &Args, shape: Shape) -> Schema {
    let all: &'static [ColumnSpec] = if shape.weight {
        &BETWEEN_WEIGHTED
    } else {
        &BETWEEN
    };
    entries::pairs(entries::columns(all, shape), shape)
}

fn between_work(args: &Args, counts: &Counts) -> Work {
    let given = [SET, OTHER_SET].map(|set| widen(args.get(set).nodes().len()));
    let given = given[0] + given[1];
    let limit = args.get(BETWEEN_MOST).unsigned_abs();
    let every = counts.entries.min(given.saturating_mul(given));
    let rows = Most {
        all: every,
        left: every.min(limit),
        part: every,
    };
    let rows = EdgeRows::holders(rows, (limit, !counts.repeats), args.shown());
    // The two sets, and the nodes of either.
    let sets = Holder::upper("sets of nodes", Bytes::fixed(8 * given));
    let holders = rows.chain([sets]).collect();
    entries::work("search the lists of the nodes", holders)
}

fn between_run(args: &Args, input: &QueryInput<'_>, memory: &Memory) -> Result<Output, Error> {
    let graph = QueryGraph::of(input)?;
    let mut reader = graph.reader(memory)?;
    let mut rows = match args.shown() {
        Some(shown) => reader.rows().showing(shown)?,
        None => reader.rows(),
    };
    let (a, b) = (args.get(SET), args.get(OTHER_SET));
    let limit = args.get(BETWEEN_MOST).unsigned_abs();
    reader.edges_between_into([a.nodes(), b.nodes()], limit, input.deadline, &mut rows)?;
    rows.output(Some("source"), "target")
}
