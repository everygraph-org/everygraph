use std::collections::BTreeMap;

use super::*;

impl Stored {
    /// `op` on the lists `both` of the projection of a directed graph, raw, 1 thread, no
    /// budget. A pair weighs the edges of its two directions, those of a loop once, summed
    /// here from the arcs.
    pub(super) fn on_projection(&self, op: &Call, both: &Side) -> Result<Output, RunError> {
        let mut pairs: Vec<BTreeMap<u32, f64>> = vec![BTreeMap::new(); self.nodes() as usize];
        for (u, v, edges) in self.arcs() {
            *pairs[u as usize].entry(v).or_default() += edges;
            if u != v {
                *pairs[v as usize].entry(u).or_default() += edges;
            }
        }
        let weights: Vec<f64> = pairs.into_iter().flat_map(BTreeMap::into_values).collect();
        assert_eq!(weights.len(), both.targets.len());
        let memory = Memory::unlimited();
        let weights =
            everygraph_core::NodeArray::try_from_fn(&memory, "test", weights.len(), |e| weights[e]);
        let weights = weights.unwrap();
        let weighs = op.needs(true).unwrap().reads(Representation::Events);
        let csr = both.csr();
        EdgeMap::with(&csr, &memory, Settings::default(), |p| {
            let lanes = run::KernelInput::out(&p, false);
            let lanes = lanes.weighted([weighs.then_some(&weights), None]);
            run::run(op, &lanes, &memory)
        })
    }

    /// The arcs of a directed graph, each with its number of edges.
    fn arcs(&self) -> impl Iterator<Item = (u32, u32, f64)> + '_ {
        let counts = self.events[0].as_ref().map(|e| &e.weights);
        let counts = counts.map(|w| w.iter().copied().collect::<Vec<f64>>());
        (0..self.nodes()).flat_map(move |u| {
            let offsets = &self.out.offsets;
            let list = offsets[u as usize] as usize..offsets[u as usize + 1] as usize;
            let count = |e: usize| counts.as_ref().map_or(1.0, |c| c[e]);
            list.map(|e| (u, self.out.targets[e], count(e)))
                .collect::<Vec<_>>()
        })
    }
}

/// Directed graphs read their in-lists and their projection, small enough for a debug
/// build: every choice gives the in-memory bits, and the bounds hold.
#[test]
fn every_choice_gives_the_bits_of_the_in_memory_run_on_directed_graphs() {
    for (n, m, seed) in [(40, 120, 1), (300, 900, 2), (1, 0, 3)] {
        let s = directed(n.max(2), m, seed);
        assert!(check(&format!("directed {n}"), &s) > 0);
        // The same file without its in-adjacency: what a call needs is built, and gives
        // the bits of the file that holds it within the plan's peak.
        let mut bare = directed(n.max(2), m, seed);
        bare.inn = None;
        assert!(check_against(&format!("directed {n}, no in-lists"), &bare, &s) > 0);
    }
}

/// The oracle's CI corpus ([`corpus`]), each graph as stored and, when directed, without
/// its in-adjacency: every choice gives the in-memory bits, and the bounds hold. Every
/// fourth graph at `pr`; each at `nightly`; and the graph of 2^21 sparse identifiers too
/// at `release`.
#[test]
fn every_choice_gives_the_bits_of_the_in_memory_run_on_the_corpus() {
    let mut checked = 0;
    let step = tier().pick(4, 1, 1);
    for graph in corpus(step, tier() == TestTier::Release) {
        let p = Projection::new(&graph);
        let s = Stored::of(&p);
        checked += check(&graph.name, &s);
        if s.directed {
            // The same file without its in-adjacency: what a call needs is built.
            let mut bare = Stored::of(&p);
            bare.inn = None;
            let name = format!("{}, no in-lists", graph.name);
            checked += check_against(&name, &bare, &s);
        }
    }
    // More than 1,000 choices on the whole corpus.
    assert!(checked > 1000 / step, "{checked}");
}

/// A star (one hub of degree 20,000, so k-core samples it and readers grow), a star of
/// 18,000 that k-core does not sample (its list is cut into parts and copied out), and a
/// path: the extremes of the frontier and reader bounds, small enough for a debug build.
#[test]
fn every_choice_gives_the_bits_of_the_in_memory_run_on_a_star_and_a_path() {
    let stars = [("star", star(20_001)), ("star of parts", star(18_001))];
    for (name, s) in stars.into_iter().chain([("path", path(20_001))]) {
        assert!(check(name, &s) > 0);
    }
}

/// `PageRank` that counts the edges of a pair reads the `.events` of both lists: every
/// choice gives the bits of the in-memory run with the counts as weights, within the
/// plan's peak.
#[test]
fn counted_edges_give_the_bits_of_the_in_memory_run() {
    for directed in [true, false] {
        let s = Stored::with_counts(&multigraph(200, 700, 5, directed), directed);
        assert!(s.events[0].is_some() && s.events[1].is_some() == directed);
        let edges = call("pagerank", vec![("weight", Arg::Choice("edges"))]);
        let pairs = bits(&s.in_memory(&pagerank("full")).unwrap());
        assert_ne!(
            bits(&s.in_memory(&edges).unwrap()),
            pairs,
            "the counts change the ranks"
        );
        assert!(check(&format!("counted, directed {directed}"), &s) > 0);
    }
}
