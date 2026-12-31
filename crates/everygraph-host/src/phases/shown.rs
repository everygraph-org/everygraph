// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a map shows of itself, on both surfaces: its plan, what each phase made, and what is made.

use everygraph_community::map::measure::Counted;
use everygraph_engine::planner::{GraphFacts, Plan};
use everygraph_map::builder;
use everygraph_map::egmap::{MapReader, Metadata, Weight};
use serde_json::{Value, json};

use super::{Found, Made, Phase};
use crate::document;
use crate::text::{counted, printable};

/// What a map is about to do.
#[derive(Clone, Copy, Debug)]
pub struct Planned<'a> {
    /// The plan of the first phase that has one and runs: the communities or the hierarchy.
    pub plan: Option<&'a Plan>,
    /// The phases that the graph's file has.
    pub keeps: &'a [Phase],
    /// What a pair counts in the groups.
    pub weight: &'a Weight,
    /// Whether it counts 1 because that was asked for.
    pub no_weight: bool,
    /// The graph.
    pub graph: &'a GraphFacts,
    /// Whether its file can keep the phases.
    pub can_keep: bool,
    /// The bytes that those which run add to it, about and at the most.
    pub grows: u64,
}

/// The bytes that the phases which `keeps` has not add to the file of `graph`: what those of graphs
/// without any structure took, whose groups have links to all others. A graph of the world takes less,
/// often a quarter: how many links its groups have is known once they are found.
pub(super) fn grows(graph: &GraphFacts, keeps: &[Phase]) -> u64 {
    /// The most that the sections of a phase stand apart.
    const APART: u64 = 128 << 10;
    let nodes = u64::from(graph.nodes);
    let pairs = if graph.directed {
        graph.entries
    } else {
        graph.entries / 2
    };
    let of = |phase| match phase {
        // 4 B a node, and the levels: 66 B a pair in a random graph of 5 pairs a node.
        Phase::Communities => APART + 32 * nodes + 64 * pairs,
        // Of a graph of pairs alone, which has the most groups; three counts at the most.
        Phase::Hierarchy => APART + 48 * nodes,
        Phase::Layout => APART + 18 * nodes,
        Phase::Tiles => 0,
    };
    let runs = Phase::ALL
        .into_iter()
        .filter(|phase| !keeps.contains(phase));
    runs.map(of).sum()
}

impl Planned<'_> {
    /// The plan document of the map (`docs/ux-contract.md` § 3.6): that of its first call, or the
    /// graph alone where the file keeps both, with `map`, what is of the map and of no call.
    #[must_use]
    pub fn document(&self) -> Value {
        let graph = self.graph;
        let mut document = self.plan.map_or_else(
            || {
                json!({
                    "schema": 1,
                    "graph": {
                        "path": graph.path,
                        "bytes": graph.bytes,
                        "nodes": graph.nodes,
                        "edges": graph.edges,
                        "directed": graph.directed,
                    },
                })
            },
            document::plan,
        );
        document["operation"] = "map".into();
        let names = |phases: &[Phase]| phases.iter().map(|p| p.name()).collect::<Vec<_>>();
        let runs: Vec<Phase> = (Phase::ALL.into_iter())
            .filter(|phase| !self.keeps.contains(phase))
            .collect();
        document["map"] = json!({
            "planned": self.plan.and(runs.first()).map(|phase| phase.name()),
            "kept": names(self.keeps),
            "to_run": names(&runs),
            "can_keep": self.can_keep,
            "grows_bytes": if self.can_keep { self.grows } else { 0 },
            "weight": word(self.weight),
            "groups": groups(self.weight, self.no_weight),
        });
        document
    }
}

/// `weight` as the option of the communities has it.
fn word(weight: &Weight) -> &str {
    match weight {
        Weight::Pairs => "pairs",
        Weight::Events => "edges",
        Weight::Sum(column) => column,
        Weight::Later(later) => &later.what,
    }
}

/// What the nodes are grouped by, for a person.
fn groups(weight: &Weight, no_weight: bool) -> String {
    match weight {
        Weight::Sum(column) => {
            let column = printable(column);
            format!("by {column}: each pair counts the sum of {column}")
        }
        Weight::Events => "by the links: each pair counts its edges (no weight column)".into(),
        _ if no_weight => "by the links: each pair counts 1".into(),
        _ => "by the links: each pair counts 1 (no weight column)".into(),
    }
}

impl Found {
    /// The detail of the line of its phase (`docs/ux-contract.md` § 4.1), its facts apart by `dot`.
    #[must_use]
    pub fn detail(self, dot: &str) -> String {
        match self {
            Self::Communities(0, _) => "0".into(),
            Self::Communities(count, modularity) => {
                let count = crate::text::count(u64::from(count));
                format!("{count}{dot}modularity {modularity:.3}")
            }
            Self::Hierarchy(levels, groups) => {
                let levels = counted(u64::from(levels), "level", "levels");
                match groups {
                    0 => levels,
                    n => format!("{levels}{dot}{}", counted(u64::from(n), "group", "groups")),
                }
            }
            Self::Layout => String::new(),
            Self::Tiles(tiles) => counted(tiles, "tile", "tiles"),
        }
    }
}

impl Made {
    pub(super) fn of<S: everygraph_core::ByteSource>(map: &MapReader<S>, bytes: u64) -> Self {
        Self {
            bytes,
            tiles: map.tile_count(),
            metadata: map.metadata().clone(),
            counts: None,
            kept: Phase::ALL.to_vec(),
            left_out: Vec::new(),
            replaced: None,
        }
    }

    /// The file document of the map at `path`, made by `job` in `seconds` (`docs/ux-contract.md`
    /// § 4.7).
    #[must_use]
    pub fn document(&self, path: &str, job: &str, seconds: f64) -> Value {
        let Metadata {
            name,
            description,
            attribution,
            source,
            ..
        } = &self.metadata;
        let mut counts = json!({"nodes": source.nodes, "edges": source.edges});
        if let Some((communities, levels, groups)) = self.counts {
            counts["communities"] = communities.into();
            counts["levels"] = levels.into();
            counts["groups"] = groups.into();
        }
        counts["tiles"] = self.tiles.into();
        json!({
            "schema": 1,
            "job": job,
            "operation": "map",
            "made": {"path": path, "kind": "map", "bytes": self.bytes},
            "counts": counts,
            "dropped": {},
            "kept": self.kept.iter().map(|phase| phase.name()).collect::<Vec<_>>(),
            "elapsed_seconds": seconds,
            "map": {
                "name": name,
                "description": description,
                "credit": attribution,
                "weight": source.weight.as_ref().map(word),
            },
        })
    }

    /// What is said below the map, a line each: that it has no node to show, what it took the place
    /// of, and what it was asked for and has not.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        let empty = "it has no node to show: it says \"This graph has no nodes.\"";
        let empty = (self.metadata.source.nodes == 0).then(|| empty.to_owned());
        let left_out = self.left_out.iter();
        let left_out = left_out.map(|left| {
            let what = match &left.what {
                builder::Asked::Measure(Counted::Sum(column)) => {
                    format!("the sums of {}", printable(column))
                }
                builder::Asked::Measure(_) => "the edges of each group".to_owned(),
                builder::Asked::Types => "the types of the nodes".to_owned(),
                builder::Asked::Layer(at) => format!("layer {at}"),
            };
            format!("without {what}: {}", left.why)
        });
        let replaced = self.replaced.iter().map(|name| {
            let name = printable(name);
            format!("it took the place of the map \"{name}\", which was of other data")
        });
        empty.into_iter().chain(replaced).chain(left_out).collect()
    }
}
