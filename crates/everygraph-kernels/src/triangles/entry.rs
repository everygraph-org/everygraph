// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `triangles` operation (ADR 0032), and its directed clustering coefficient, called
//! as `triangles(use_direction=True)`.

use everygraph_core::Memory;

use super::{
    COUNTS, Degrees, GRAIN, NEIGHBOURS, Prepared, coefficients, directed_clustering, prepare,
};
use crate::edge_map::{Error, Source, blocks};
use crate::operation::{
    Args, Building, BuiltValue, Bytes, Category, Column, ColumnSpec, Counts, Derived, Entry, Fact,
    FactSpec, FactType, First, Holder, Kernel, KernelInput, Literal, Needs, Output, Pass,
    Representation, ResultColumnType, Returns, SUM, Schema, Stage, Times, Unsupported, Usage, Work,
};

const CLUSTERING: &str = "clustering";

const FORWARD_LISTS: &str = "forward lists";
const ORIENTING: &str = "orienting";
const ORIENT: &str = "orient the edges into memory";

/// The forward lists of the undirected projection, or the triangles counted without them
/// ([`Prepared`]). The counters of these are the ones that a call declares ([`counting`]), and
/// it makes no others: so the least that this holds beside them is the neighbours.
const FORWARD: Derived = Derived {
    name: "forward",
    phase: ORIENTING,
    step: "orient the edges into memory, or count on them",
    holds: FORWARD_LISTS,
    reused_by: "calls",
    needs: Needs::OUT.with(Representation::Projection, Usage::Needs),
    work: |c| Building {
        holders: vec![orienting(c, 2).at_least(Bytes::nodes(4))],
        readers: 1,
        passes: orientation(Times::Between(1, 2)),
        adds: size_of::<Degrees>() as u64,
        held: lists(2).at_least(Bytes::nodes(4)),
    },
    build: &Prepare,
};

/// Triangles and clustering coefficients of the undirected projection (`docs/spec/
/// graph-semantics.md` § 5.3, § 5.4).
pub(crate) static ENTRY: Entry = Entry::new(
    "triangles",
    Category::Structure,
    "the triangles through each node and its clustering coefficient, direction ignored",
    Returns::Fixed(
        Schema::nodes(
            &[
                ColumnSpec::new(
                    "triangles",
                    ResultColumnType::U64,
                    "the triangles through the node",
                ),
                ColumnSpec::new(
                    CLUSTERING,
                    ResultColumnType::F64,
                    "the fraction of the pairs of the node's neighbours that are joined; 0 \
                 below two neighbours",
                ),
            ],
            First::Highest("triangles"),
        )
        .facts(&[
            FactSpec::new(
                "triangles_total",
                FactType::Count,
                "the triangles of the graph",
            )
            .phrase("{} triangle", "{} triangles")
            .summary(),
            FactSpec::new(
                "transitivity",
                FactType::Real,
                "the fraction of the paths of two edges that a third edge closes",
            ),
        ]),
    ),
    |_, c| Work {
        stages: vec![
            counting(c, None),
            Stage {
                left_of_own: Some(neighbours()),
                ..clustering(vec![
                    // The counters, then the coefficients in their place.
                    Holder::exact(
                        "triangles and clustering",
                        Bytes::nodes(16),
                        &["triangles", CLUSTERING],
                    ),
                    Holder::upper("partial sums", Bytes::fixed(sums(c))),
                ])
            },
        ],
    },
    &Count,
)
.needs(|_, _| Ok(Needs::OUT.own(&[&FORWARD])));

/// The local clustering coefficient of LDBC Graphalytics on a directed graph: the arcs
/// among each node's neighbours in either direction.
pub(crate) static DIRECTED: Entry = Entry::new(
    "triangles",
    Category::Structure,
    "the clustering coefficient of each node of a directed graph, by the arcs among its \
     neighbours (LDBC Graphalytics)",
    Returns::Fixed(Schema::nodes(
        &[ColumnSpec::new(
            CLUSTERING,
            ResultColumnType::F64,
            "the arcs among the node's neighbours in either direction, over their ordered \
         pairs; 0 below two neighbours",
        )],
        First::Highest(CLUSTERING),
    )),
    |_, c| Work {
        stages: vec![
            Stage {
                name: Some(ORIENTING),
                step: ORIENT,
                holders: vec![orienting(c, 5)],
                readers: 1,
                passes: orientation(Times::exactly(2)),
                adds: SUM,
                left_of_own: None,
            },
            counting(c, Some(planned_lists(c, 5))),
            clustering(vec![
                neighbours(),
                Holder::exact(
                    "counters and clustering",
                    Bytes::nodes(16),
                    &[COUNTS, CLUSTERING],
                ),
            ]),
        ],
    },
    &Directed,
)
.flag("use_direction")
.needs(|_, directed| {
    if directed {
        Ok(Needs::OUT.with(Representation::InLists, Usage::Needs))
    } else {
        Err(Unsupported {
            reason: "there is no direction to use: on an undirected graph the arcs among \
                     the neighbours are twice the pairs",
            instead: &[("use_direction", Literal::Bool(false))],
            gives: "the clustering coefficients",
        })
    }
});

/// The forward lists once built: 16 bytes a node and one offset more, and `per_entry`
/// bytes an entry of the lists they are built from: 4 a pair, one per two entries of
/// symmetric lists; 5 with its arcs, as many pairs as entries of the out-lists of a
/// directed graph at the most.
fn lists(per_entry: u64) -> Holder {
    Holder::upper(
        FORWARD_LISTS,
        Bytes::nodes(16).and_entries(per_entry).and(8),
    )
    .at_least(Bytes::nodes(16).and(8))
}

/// The forward lists as state of a call that reads the graph's own lists too: beside them,
/// the starts of the reduction blocks of their edge map and the end (4 bytes each). The
/// planner counts those of the maps of the lists a run gives its kernel, which holds them
/// to its end.
fn planned_lists(c: &Counts, per_entry: u64) -> Holder {
    let starts = Bytes::nodes(16).and(8 + (u64::from(blocks(c.nodes)) + 1) * 4);
    Holder::upper(FORWARD_LISTS, starts.and_entries(per_entry)).at_least(starts)
}

/// The forward lists while they are built: beside them, the rank of each node (4 bytes),
/// and two ends for each of the scans' chunks, no more than the reduction blocks and one
/// (8 bytes each). Before their offsets are made, the degrees and their counting sort take
/// less: 8 bytes a node, and at most 6 a node and 80 in the sort's table.
fn orienting(c: &Counts, per_entry: u64) -> Holder {
    let ends = (u64::from(blocks(c.nodes)) + 1) * 16 + 80;
    let built = Bytes::nodes(20).and_entries(per_entry).and(8 + ends);
    Holder::upper(FORWARD_LISTS, built).at_least(Bytes::nodes(20).and(8))
}

/// A scan counts each forward list, a scan writes it; one scan counts by id.
fn orientation(times: Times) -> Vec<Pass> {
    vec![Pass::scan("orientation", times)]
}

/// The stage that counts, with the forward `lists` when they are state of the call. A
/// worker counts the triangles of each position of a forward list (8 bytes): it holds at
/// most `√Σ d` nodes, each of degree `d` at least its length. `Σ d` is the entries, or
/// twice the out-entries of a directed graph, whose two lists are merged; undirected, a
/// list is no longer than the longest list too. A kernel that is given the forward lists
/// makes an edge map of them alone, whose blocks are the planner's partial values; one that
/// built them holds the maps of the graph's lists too ([`planned_lists`]).
fn counting(c: &Counts, lists: Option<Holder>) -> Stage {
    let longest = if c.directed {
        (2 * c.entries).isqrt()
    } else {
        c.entries.isqrt().min(c.max_degree.into())
    };
    let own = [
        Holder::exact("counters", Bytes::nodes(8), &[COUNTS]),
        Holder::upper(
            "counts per list position",
            Bytes::ZERO.and_workers(8 * longest),
        ),
    ];
    Stage {
        name: None,
        step: "count triangles",
        holders: lists.into_iter().chain(own).collect(),
        readers: 0,
        passes: Vec::new(),
        adds: SUM,
        left_of_own: None,
    }
}

/// Each node's neighbours, all that is read of the forward lists once their triangles are
/// counted.
fn neighbours() -> Holder {
    Holder::exact("neighbours", Bytes::nodes(4), &[NEIGHBOURS])
}

/// The stage that turns the counts into coefficients.
fn clustering(holders: Vec<Holder>) -> Stage {
    Stage {
        name: Some(CLUSTERING),
        step: "compute clustering",
        holders,
        readers: 0,
        passes: Vec::new(),
        adds: SUM,
        left_of_own: None,
    }
}

/// The partial sums of the paths of two edges, 16 bytes per [`GRAIN`] nodes.
fn sums(c: &Counts) -> u64 {
    u64::from(c.nodes).div_ceil(GRAIN.get() as u64) * 16
}

struct Prepare;

impl Kernel<BuiltValue> for Prepare {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<BuiltValue, Error> {
        let prepared = prepare(lanes.out, memory, lanes.settings)?;
        let held = prepared.reserved_bytes();
        Ok((Box::new(prepared), held))
    }
}

struct Count;

impl Kernel for Count {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let t = coefficients(lanes.own::<Prepared>(&FORWARD)?, memory, lanes.settings)?;
        Ok(Output::columns(vec![
            ("triangles", Column::U64(t.triangles)),
            (CLUSTERING, Column::F64(t.clustering)),
        ])
        .with_facts(vec![
            ("triangles_total", Fact::Count(t.total)),
            ("transitivity", Fact::Real(t.transitivity)),
        ]))
    }
}

struct Directed;

impl Kernel for Directed {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let inn = lanes
            .inn
            .ok_or(Error::Invalid("directed clustering: no in-lists"))?;
        let c = directed_clustering(lanes.out, inn, memory, lanes.settings)?;
        Ok(Output::column(CLUSTERING, Column::F64(c)))
    }
}
