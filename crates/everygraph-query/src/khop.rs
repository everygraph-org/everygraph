// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `khop` (`docs/api-sketch.md` § 3.2, the order of § 2.12).

use std::ops::ControlFlow;

use everygraph_core::{Memory, SegVec, usize_of, widen};
use everygraph_kernels::edge_map::{Error, Source};
use everygraph_kernels::operation::{
    self, Arg, Args, Bytes, Column, ColumnSpec, Counts, Cut, Deadline, Entry, Fact, FactSpec,
    FactType, First, Holder, Needs, Output, Param, QueryInput, Range, Reached, Representation,
    ResultColumnType, Returns, TIMEOUT, Truncated, Usage, Work, kind,
};

use crate::entries::{self, DIRECTION, LIMIT};
use crate::rows::ROWS;
use crate::seen::Seen;
use crate::{Direction, QueryGraph, Reader, rows_of};

/// The nodes within `k` hops of a node, nearest first: `node`, `distance`.
#[derive(Debug)]
pub struct Hops {
    /// The nodes.
    pub node: SegVec<u32>,
    /// Their distance from the start.
    pub distance: SegVec<u32>,
    /// Whether, and how, the result was cut short.
    pub truncated: Option<Truncated>,
}

/// The fewest entries of the first part of a list: a smaller part costs about the same.
const MIN_PREFIX: usize = 32;
/// Entries between two looks at the deadline inside one list.
const DEADLINE_EVERY: usize = 4096;

impl Hops {
    /// No rows, held under `memory`: for [`Reader::khop_into`].
    #[must_use]
    pub fn new(memory: &Memory) -> Self {
        Self {
            node: SegVec::new(memory, ROWS),
            distance: SegVec::new(memory, ROWS),
            truncated: None,
        }
    }
}

impl<S: Source> Reader<'_, '_, S> {
    /// The nodes within `k` hops of `node` in `direction`, with their distance: by
    /// distance, then in discovery order — the position of the node's parent in the
    /// previous distance's order, then the node's position in that parent's list. The
    /// traversal stops when `limit` rows exist and one more node is found. A list is
    /// read in parts, each as long as all before it, only as far as the traversal goes;
    /// the entries read are those of the rows, of the nodes met before, and of the
    /// search for the one more node. `deadline` is asked between lists and every 4,096
    /// entries.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a node that is not below the number of nodes, a `limit` of 0,
    /// and `In` or `Both` without in-lists; those of the lists and of the memory.
    pub fn khop(
        &mut self,
        node: u32,
        k: u32,
        direction: Direction,
        limit: u64,
        deadline: &dyn Deadline,
    ) -> Result<Hops, Error> {
        let mut out = Hops::new(&self.memory);
        self.khop_into(node, k, direction, limit, deadline, &mut out)?;
        Ok(out)
    }

    /// [`khop`](Self::khop) into `out`, whose rows it replaces and whose memory it
    /// reuses: many queries on one thread then allocate only when a result grows.
    ///
    /// # Errors
    ///
    /// As [`khop`](Self::khop).
    pub fn khop_into(
        &mut self,
        node: u32,
        k: u32,
        direction: Direction,
        limit: u64,
        deadline: &dyn Deadline,
        out: &mut Hops,
    ) -> Result<(), Error> {
        let most = rows_of(limit)?;
        let g = self.graph;
        let (v, direction) = (g.node(node)?, g.lists(direction)?);
        let rows = most.min(usize_of(g.nodes()));
        out.node.clear();
        out.distance.clear();
        out.truncated = None;
        out.node.try_reserve(rows)?;
        out.distance.try_reserve(rows)?;
        self.with_seen(rows.saturating_add(1), |r, seen| {
            seen.insert(v)?;
            out.node.try_push(v)?;
            out.distance.try_push(0)?;
            let cut = r.traverse(k, direction, most, deadline, seen, out)?;
            out.truncated = cut.map(|t| Truncated { limit, ..t });
            Ok(())
        })
    }

    /// The hops after the first row of `out`; the cut, if any, its `limit` left to the
    /// caller.
    fn traverse(
        &mut self,
        k: u32,
        direction: Direction,
        most: usize,
        deadline: &dyn Deadline,
        seen: &mut Seen,
        out: &mut Hops,
    ) -> Result<Option<Truncated>, Error> {
        let cut = |by, d, out: &Hops| {
            Some(Truncated {
                by,
                limit: 0,
                rows: widen(out.node.len()),
                reached: Some(Reached::Hop(d)),
                total: None,
            })
        };
        let (mut start, mut d) = (0, 0);
        while d < k && start < out.node.len() {
            let end = out.node.len();
            d += 1;
            for i in start..end {
                if deadline.passed() {
                    return Ok(cut(Cut::Timeout, d, out));
                }
                let first = (most - out.node.len() + 1).max(MIN_PREFIX);
                let mut read = 0_usize;
                let stop = self.walk(out.node[i], direction, first, |u| {
                    read += 1;
                    if read.is_multiple_of(DEADLINE_EVERY) && deadline.passed() {
                        return Ok(ControlFlow::Break(Cut::Timeout));
                    }
                    if !seen.insert(u)? {
                        return Ok(ControlFlow::Continue(()));
                    }
                    if out.node.len() == most {
                        return Ok(ControlFlow::Break(Cut::Limit));
                    }
                    out.node.try_push(u)?;
                    out.distance.try_push(d)?;
                    Ok(ControlFlow::Continue(()))
                })?;
                if let Some(by) = stop {
                    return Ok(cut(by, d, out));
                }
            }
            start = end;
        }
        Ok(None)
    }
}

static PARAMS: [Param; 5] = [
    Param::node("node", "the node to start from"),
    Param::required_count("k", "the most hops"),
    DIRECTION,
    LIMIT,
    Param::real(TIMEOUT, 10.0, "the most seconds that it takes")
        .range(Range::Real(0.0, f64::INFINITY)),
];
const NODE: Arg<kind::Node> = Arg::new(&PARAMS, "node");
const K: Arg<kind::Count> = Arg::new(&PARAMS, "k");
const FOLLOWS: Arg<kind::Choice> = Arg::new(&PARAMS, "direction");
const MOST: Arg<kind::Int> = Arg::new(&PARAMS, "limit");

static COLUMNS: [ColumnSpec; 2] = [
    ColumnSpec::new("node", ResultColumnType::Node, "a node within reach"),
    ColumnSpec::new(
        "distance",
        ResultColumnType::U32,
        "its hops from the node asked about",
    ),
];

static FACTS: [FactSpec; 2] = [
    FactSpec::new("nodes", FactType::Count, "the nodes within reach")
        .phrase("{} node", "{} nodes")
        .summary(),
    FactSpec::new("within", FactType::Count, "the most hops asked for")
        .phrase("within {} hop", "within {} hops")
        .summary(),
];

pub(crate) static KHOP: Entry = Entry::query(
    "khop",
    "The nodes within some hops of a node, nearest first",
    Returns::Fixed(entries::rows(&COLUMNS, First::Order("distance")).facts(&FACTS)),
    work,
    run,
)
.params(&PARAMS)
.needs(|args, directed| {
    let follows = Direction::named(args.get(FOLLOWS));
    Ok(if directed && follows != Direction::Out {
        Needs::OUT.with(Representation::InLists, Usage::Needs)
    } else {
        Needs::OUT
    })
});

fn work(args: &Args, counts: &Counts) -> Work {
    let rows = args.get(MOST).unsigned_abs().min(counts.nodes.into());
    let most = usize::try_from(rows).unwrap_or(usize::MAX);
    let holders = vec![
        Holder::upper(operation::ROWS, Bytes::fixed(8 * rows)),
        Seen::holder(counts.nodes, most.saturating_add(1)),
    ];
    entries::work("follow the edges hop by hop", holders)
}

fn run(args: &Args, input: &QueryInput<'_>, memory: &Memory) -> Result<Output, Error> {
    let graph = QueryGraph::of(input)?;
    let (follows, limit) = (args.get(FOLLOWS), args.get(MOST).unsigned_abs());
    let mut reader = graph.reader(memory)?;
    let hops = reader.khop(
        args.get(NODE),
        args.get(K),
        Direction::named(follows),
        limit,
        input.deadline,
    )?;
    let rows = hops.node.len();
    let columns = vec![
        ("node", Column::Node(hops.node.into())),
        ("distance", Column::U32(hops.distance.into())),
    ];
    Ok(Output {
        truncated: hops.truncated,
        ..Output::columns(columns).with_facts(vec![
            ("nodes", Fact::Count(widen(rows))),
            ("within", Fact::Count(args.get(K).into())),
        ])
    })
}
