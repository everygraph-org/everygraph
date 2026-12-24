// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `triangles` operation (ADR 0032), and its directed clustering coefficient, called
//! as `triangles(use_direction=True)`.

use everygraph_core::Memory;

use super::{GRAIN, directed_clustering, triangles};
use crate::edge_map::{Error, Source, blocks};
use crate::operation::{
    Args, Bytes, Category, Column, ColumnSpec, Counts, Entry, Fact, FactSpec, FactType, Holder,
    Kernel, KernelInput, Literal, Needs, Output, Pass, Representation, ResultColumnType, Returns,
    Schema, Times, Unsupported, Usage, Work,
};

const CLUSTERING: &str = "clustering";

/// Triangles and clustering coefficients of the undirected projection (`docs/spec/
/// graph-semantics.md` § 5.3, § 5.4).
pub(crate) static ENTRY: Entry = Entry::new(
    "triangles",
    Category::Structure,
    "the triangles through each node and its clustering coefficient, direction ignored",
    Returns::Fixed(
        Schema::nodes(&[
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
        ])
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
    |_, c| work(c, 2),
    &Count,
)
.needs(|_, _| Ok(Needs::OUT.with(Representation::Projection, Usage::Needs)));

/// The local clustering coefficient of LDBC Graphalytics on a directed graph: the arcs
/// among each node's neighbours in either direction.
pub(crate) static DIRECTED: Entry = Entry::new(
    "triangles",
    Category::Structure,
    "the clustering coefficient of each node of a directed graph, by the arcs among its \
     neighbours (LDBC Graphalytics)",
    Returns::Fixed(Schema::nodes(&[ColumnSpec::new(
        CLUSTERING,
        ResultColumnType::F64,
        "the arcs among the node's neighbours in either direction, over their ordered \
         pairs; 0 below two neighbours",
    )])),
    |_, c| work(c, 5),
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

/// Each node's neighbours (4 bytes) to the end. Then, at different times, and at most
/// at once: the node of each rank (4) with the forward lists (8 a node, and `per_entry`
/// bytes an entry: 4 per pair and, on a directed graph, its arcs, with as many pairs as
/// entries of the out-lists, or half the entries of symmetric lists) and the counters
/// (8) while they are counted; before, the ranks (4) in place of the counters, or the
/// degrees and their counting sort (8) with the nodes of the ranks; after, the counters
/// or the result columns (16). A worker counts the triangles of each position of a
/// forward list (8), and a forward list holds at most `√Σ d` nodes, each of degree `d`
/// at least its length (`Σ d` being the entries, or twice the entries on a directed
/// graph, whose rank adds in- and out-degrees); undirected, no more than the longest
/// list. Besides: 8 bytes per reduction block, the ends of the scans' chunks and later
/// the block starts of the forward lists' plan, and 16 per [`GRAIN`] nodes for the
/// partial sums. The count phase needs at least the forward
/// offsets, the node of each rank and the counters.
///
/// On a directed graph the pairs are between half the out-entries, when every arc has
/// its reverse, and all of them. No count known before the run tells them apart, so the
/// bound takes all of them: on a graph whose arcs all have their reverse, the forward
/// lists hold half of what it counts for them. So does the projection, whose entries the
/// planner counts as the out-entries and the in-entries.
fn work(c: &Counts, per_entry: u64) -> Work {
    let longest = if c.directed {
        (2 * c.entries).isqrt()
    } else {
        c.entries.isqrt().min(c.max_degree.into())
    };
    let sums = u64::from(c.nodes).div_ceil(GRAIN.get() as u64) * 16;
    let chunks = (u64::from(blocks(c.nodes)) + 1) * 8;
    Work::one(
        "count triangles",
        vec![
            Holder::exact("neighbours", Bytes::nodes(4), &["triangle neighbours"]),
            Holder::upper(
                "forward lists and counters, then the result",
                Bytes::nodes(20)
                    .and_entries(per_entry)
                    .and(8 + sums + chunks),
            )
            .at_least(Bytes::nodes(20).and(8)),
            Holder::upper(
                "counts per list position",
                Bytes::ZERO.and_workers(8 * longest),
            ),
        ],
        1,
        // A scan counts each forward list, a scan writes it.
        vec![Pass::scan("orientation", Times::exactly(2))],
    )
}

struct Count;

impl Kernel for Count {
    fn run<S: Source>(
        &self,
        _: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let t = triangles(lanes.out, memory, lanes.settings)?;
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
