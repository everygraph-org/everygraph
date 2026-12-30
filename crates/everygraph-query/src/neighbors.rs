// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `neighbors` and `has_edge` (`docs/api-sketch.md` § 3.2).

use std::ops::ControlFlow;

use everygraph_core::{Memory, SegVec, widen};
use everygraph_kernels::edge_map::{Error, Source};
use everygraph_kernels::operation::{
    self, Arg, Args, Asked, Bytes, Column, ColumnSpec, Counts, Cut, Deadline, Domain, Entry, First,
    Holder, Output, Param, QueryInput, Reached, ResultColumnType, Returns, Schema, Shape,
    Truncated, Work, kind,
};

use crate::entries::{self, DIRECTION, LIMIT_OF_EACH};
use crate::graph::Has;
use crate::rows::{EdgeRows, Most, ROWS};
use crate::seen::Seen;
use crate::{Direction, QueryGraph, Reader, rows_of};

/// The nodes that a query tells apart by comparing them, which holds nothing.
const FEW: usize = 32;

impl<S: Source> Reader<'_, '_, S> {
    /// The neighbours of each node of `nodes` in `direction`, in graph order: one row
    /// per distinct neighbour, of each node at most `limit`, those with the highest weight, or
    /// without one the most edges. A node given twice is answered
    /// once, at its first place; one that the graph does not have ([`Asked::UNKNOWN`]) has a
    /// row without a value. A node with a kept loop lists itself once. Under
    /// `Both`, a pair's two directions are one row: the sums of both. `deadline` is asked
    /// between nodes: a query that it stops has the rows of the nodes before.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a node that is not below the number of nodes, a `limit` of 0,
    /// and `In` or `Both` without in-lists; those of the lists and of the memory.
    pub fn neighbors(
        &mut self,
        nodes: Asked<'_>,
        direction: Direction,
        limit: u64,
        deadline: &dyn Deadline,
    ) -> Result<EdgeRows, Error> {
        let mut out = self.rows();
        self.neighbors_into(nodes, direction, limit, deadline, &mut out)?;
        Ok(out)
    }

    /// No rows, with the columns of this graph: for
    /// [`neighbors_into`](Self::neighbors_into).
    #[must_use]
    pub fn rows(&self) -> EdgeRows {
        EdgeRows::empty(&self.memory, self.graph.has())
    }

    /// [`neighbors`](Self::neighbors) into `out`, whose rows it replaces and whose memory
    /// it reuses: many queries on one thread then allocate only when a result grows.
    ///
    /// # Errors
    ///
    /// As [`neighbors`](Self::neighbors); [`Error::Invalid`] for rows made for another
    /// graph's columns.
    pub fn neighbors_into(
        &mut self,
        nodes: Asked<'_>,
        direction: Direction,
        limit: u64,
        deadline: &dyn Deadline,
        out: &mut EdgeRows,
    ) -> Result<(), Error> {
        let most = rows_of(limit)?;
        let g = self.graph;
        let direction = g.lists(direction)?;
        let has = g.has();
        if out.has() != has {
            return Err(Error::Invalid("rows made for another graph's columns"));
        }
        let given = nodes.nodes();
        let (mut all, mut left, mut longest, mut unknown) = (0_u64, 0_u64, 0, 0);
        for &v in given {
            if v == Asked::UNKNOWN {
                unknown += 1;
            } else {
                let degree = u64::from(g.degree(g.node(v)?, direction));
                all = all.saturating_add(degree);
                left = left.saturating_add(degree.min(limit));
                longest = longest.max(degree);
            }
        }
        // As the plan counts them: a node that is given again has no more rows.
        let every = longest * u64::from(g.nodes());
        let rows = Most {
            all: all.min(every),
            left: left.min(every).saturating_add(unknown),
            part: longest,
        };
        out.begin(rows, most, g.alike(direction))?;
        let (mut cut, mut stopped) = (0, false);
        // The rows of a node, or one without a value; `new` tells a node that was not answered.
        let mut answer = |r: &mut Self, v, new: bool| -> Result<(), Error> {
            if v == Asked::UNKNOWN {
                out.push_null()?;
            } else if new {
                let want = (has, out.wanted());
                let unread = r.gather(v, direction, want, |u, x| out.push(v, u, x))?;
                out.pass(unread);
                cut += u64::from(out.end_part()?);
            }
            Ok(())
        };
        if given.len() > FEW {
            self.with_seen(given.len(), |r, seen| {
                for &v in given {
                    stopped = deadline.passed();
                    if stopped {
                        break;
                    }
                    let new = v != Asked::UNKNOWN && seen.insert(v)?;
                    answer(r, v, new)?;
                }
                Ok(())
            })?;
        } else {
            for (i, &v) in given.iter().enumerate() {
                stopped = deadline.passed();
                if stopped {
                    break;
                }
                answer(self, v, !given[..i].contains(&v))?;
            }
        }
        let count = out.finish()?;
        let several = matches!(nodes, Asked::Many(_));
        out.truncated = (cut > 0).then(|| Truncated {
            by: Cut::Limit,
            limit,
            rows: count.left,
            reached: several.then(|| Reached::Nodes {
                cut,
                of: widen(given.len()),
            }),
            total: (!stopped).then_some(count.all),
        });
        Ok(())
    }

    /// Whether `source` has an edge to `target` (either way on an undirected graph);
    /// `has_edge(a, a)` is true exactly when `a` has a kept loop. Looks in the shorter
    /// of the two lists that can tell.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a node that is not below the number of nodes; those of the
    /// lists and of the memory.
    pub fn has_edge(&mut self, source: u32, target: u32) -> Result<bool, Error> {
        let g = self.graph;
        let (read, find, direction) = self.side_for(g.node(source)?, g.node(target)?);
        let mut has = false;
        self.search(read, direction, &[find], Has::default(), |_, _| {
            has = true;
            Ok(ControlFlow::Break(()))
        })?;
        Ok(has)
    }

    /// The list to read and the node to find in it for `has_edge(a, b)`: the shorter one.
    fn side_for(&self, a: u32, b: u32) -> (u32, u32, Direction) {
        let g = self.graph;
        let out = g.degree(a, Direction::Out);
        if !g.is_directed() {
            return if g.degree(b, Direction::Out) < out {
                (b, a, Direction::Out)
            } else {
                (a, b, Direction::Out)
            };
        }
        match g.lists(Direction::In) {
            Ok(_) if g.degree(b, Direction::In) < out => (b, a, Direction::In),
            _ => (a, b, Direction::Out),
        }
    }
}

const NODE: ColumnSpec = ColumnSpec::new("node", ResultColumnType::Node, "the node asked about");
const NEIGHBOR: ColumnSpec = ColumnSpec::new(
    "neighbor",
    ResultColumnType::Node,
    "a neighbour of the node",
);

static OF_ONE: [ColumnSpec; 4] = entries::with_edges([NEIGHBOR], false);
static OF_ONE_WEIGHTED: [ColumnSpec; 5] = entries::with_weight([NEIGHBOR], false);
static OF_MANY: [ColumnSpec; 5] = entries::with_edges([NODE, NEIGHBOR], true);
static OF_MANY_WEIGHTED: [ColumnSpec; 6] = entries::with_weight([NODE, NEIGHBOR], true);

static PARAMS: [Param; 3] = [
    Param::asked(
        "nodes",
        "one node, or several: a column `node` then says whose neighbour each row is",
    ),
    DIRECTION,
    LIMIT_OF_EACH,
];
const NODES: Arg<kind::Asked> = Arg::new(&PARAMS, "nodes");
const FOLLOWS: Arg<kind::Choice> = Arg::new(&PARAMS, "direction");
const MOST: Arg<kind::Int> = Arg::new(&PARAMS, "limit");

pub(crate) static NEIGHBORS: Entry = Entry::query(
    "neighbors",
    "The neighbours of a node, and what joins it to each",
    Returns::Of(neighbors_result),
    neighbors_work,
    neighbors_run,
)
.params(&PARAMS)
.needs(|args, directed| {
    Ok(entries::needs(
        Direction::named(args.get(FOLLOWS)),
        directed,
    ))
});

fn neighbors_result(args: &Args, shape: Shape) -> Schema {
    let columns = match (args.get(NODES), shape.weight) {
        (Asked::One(_), false) => entries::columns(&OF_ONE, shape),
        (Asked::One(_), true) => entries::columns(&OF_ONE_WEIGHTED, shape),
        (Asked::Many(_), false) => entries::columns(&OF_MANY, shape),
        (Asked::Many(_), true) => entries::columns(&OF_MANY_WEIGHTED, shape),
    };
    entries::pairs(columns, shape)
}

fn neighbors_work(args: &Args, counts: &Counts) -> Work {
    let asked = args.get(NODES);
    let nodes = asked.nodes();
    let given = nodes.len();
    // A node that is given again has no more rows; one that the graph does not have has one.
    let unknown = nodes.iter().filter(|&&v| v == Asked::UNKNOWN).count();
    let limit = args.get(MOST).unsigned_abs();
    let longest = u64::from(counts.max_degree);
    let every = u64::from(counts.nodes) * longest;
    let left = limit.saturating_mul(widen(given - unknown));
    let rows = Most {
        all: counts.entries.min(every),
        left: (counts.entries.min(left).min(every)).saturating_add(widen(unknown)),
        part: longest,
    };
    let one_way = !counts.directed || args.get(FOLLOWS) != "both";
    let alike = !counts.repeats && one_way;
    let mut holders: Vec<_> = EdgeRows::holders(rows, (limit, alike), args.shown()).collect();
    if given > FEW {
        holders.push(Seen::holder(counts.nodes, given));
    }
    entries::work("read the lists of the nodes", holders)
}

fn neighbors_run(args: &Args, input: &QueryInput<'_>, memory: &Memory) -> Result<Output, Error> {
    let graph = QueryGraph::of(input)?;
    let mut reader = graph.reader(memory)?;
    let nodes = args.get(NODES);
    let direction = Direction::named(args.get(FOLLOWS));
    let mut rows = match args.shown() {
        Some(shown) => reader.rows().showing(shown)?,
        None => reader.rows(),
    };
    let limit = args.get(MOST).unsigned_abs();
    reader.neighbors_into(nodes, direction, limit, input.deadline, &mut rows)?;
    let many = matches!(nodes, Asked::Many(_)).then_some("node");
    rows.output(many, "neighbor")
}

static ENDS: [Param; 2] = [
    Param::node("source", "the node that the edge leaves"),
    Param::node("target", "the node that it reaches"),
];
const SOURCE: Arg<kind::Node> = Arg::new(&ENDS, "source");
const TARGET: Arg<kind::Node> = Arg::new(&ENDS, "target");

static HAS_EDGE_COLUMNS: [ColumnSpec; 1] = [ColumnSpec::new(
    "has_edge",
    ResultColumnType::Bool,
    "whether the first node has an edge to the second",
)];

pub(crate) static HAS_EDGE: Entry = Entry::query(
    "has_edge",
    "Whether a node has an edge to another",
    Returns::Fixed(Schema {
        domain: Domain::One,
        ..Schema::nodes(&HAS_EDGE_COLUMNS, First::Order("has_edge")).unstored()
    }),
    |_, _| {
        let row = Holder::upper(operation::ROWS, Bytes::fixed(1));
        entries::work("search the shorter list", vec![row])
    },
    |args, input, memory| {
        let graph = QueryGraph::of(input)?;
        let has = (graph.reader(memory)?).has_edge(args.get(SOURCE), args.get(TARGET))?;
        let mut one = SegVec::new(memory, ROWS);
        one.try_resize(1, has)?;
        Ok(Output::column("has_edge", Column::Bool(one.into())))
    },
)
.params(&ENDS)
.needs(|_, _| Ok(entries::shorter()));
