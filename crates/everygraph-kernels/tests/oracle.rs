// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The operations of the crate's registry through the correctness oracle, each run by the
//! call of its entry as the engine runs it: `PageRank` (weighted, directed, personalized,
//! with kept loops), BFS with its parents, weak components, strong components, core
//! numbers and degrees, triangles, clustering and transitivity; and by their kernels
//! eigenvector centrality and SSSP, which have no entry yet. A test fails when an entry
//! of the registry meets no reference ([`every_entry_meets_a_reference`]).
//! Each runs on the CI corpus under every configuration that must not change a result —
//! 1, 3 and 8 threads,
//! chunks of 64 and 65,536 entries, and four sources: raw arrays, the compressed format
//! in the heap, memory-mapped from a file, and streamed from a file in the smallest
//! window (4 KiB) with every second scan in reverse order.
//! Results must be identical bit for bit across all 24, and match the in-process
//! references and the invariants. SSSP's peak reservation must stay within the state
//! its documentation declares.
//!
//! The adjacency is stored as the engine stores it: a kept loop is the entry `v` in the
//! list of `v`, with the loop's weight, and a cost of 0, which must never shorten a
//! path. On a directed graph the in-lists are the in-adjacency that `everygraph-ingest`
//! derives from the out-adjacency, and the undirected projection (core numbers,
//! degrees) merges the out-lists with it; both are checked equal to the oracle's own.
//!
//! With `EVERYGRAPH_ORACLE_CORPUS` set to a corpus directory that `oracle-ref run` has
//! filled (`oracle/run-ci.sh` does), the graphs are read from there and compared with
//! NetworkX, python-igraph and scipy as well.

#![forbid(unsafe_code)]
// Tests write the files that the mapped and streamed sources read.
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]
// Test code on small, generated graphs: casts cannot truncate, and a summary line is printed.
#![allow(
    clippy::cast_possible_truncation,
    clippy::disallowed_macros,
    clippy::print_stderr,
    clippy::doc_markdown,
    clippy::type_complexity
)]

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use everygraph_core::{Budget, Memory, NodeArray, par};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, encode, merge};
use everygraph_kernels::edge_map::{
    Buckets, Compressed, EdgeMap, Raw, Settings, Source, View, set_tasks_bytes,
};
use everygraph_kernels::operation::{
    Call, Counts, Entry, KernelInput, KernelSource, Representation, Value,
};
use everygraph_kernels::pagerank::{self, Eigenvector, PullLists};
use everygraph_kernels::result::{Column, Fact, Output as RunOutput, is_valid};
use everygraph_kernels::sssp::{FUSE, Sssp, sssp};
use everygraph_kernels::traversal::UNREACHED;
use everygraph_kernels::weights::Weights;
use everygraph_oracle::corpus::{Tier, entries};
use everygraph_oracle::plugin::{
    Case, Config, KernelUnderTest, Options, Prepared, Regime, Storage, run,
};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::{Kernel, Output};
use support::{Lists, with_loops};

mod support;

/// Iterated to well inside the oracle's 1e-9: the error after stopping is at most
/// `tol · α / (1 − α)`.
const PAGERANK_TOL: f64 = 1e-14;
/// Iterations at most, far more than `PAGERANK_TOL` takes on the corpus.
const PAGERANK_ITERATIONS: u32 = 1000;

/// The error after stopping is about `tol / (1 − r)`, `r` the ratio of the two largest
/// eigenvalues of `I + Aᵀ`: about 0.999 on the corpus's paths and grids.
const EIGENVECTOR: Eigenvector = Eigenvector {
    tol: 1e-13,
    max_iter: 200_000,
};

/// The lists a kernel reads on a directed graph: the in-adjacency derived from the
/// out-adjacency, or the undirected projection merged from both, checked byte-equal to
/// the encoding of the oracle's lists; those lists, with the oracle's per-entry columns.
fn derived(which: Which, p: &Projection) -> Lists {
    let out = with_loops(&p.out, p);
    let out = encode(&out.offsets, &out.targets).unwrap();
    let inn = support::in_adjacency(&out);
    let lists = match which {
        Which::In => inn,
        _ => {
            let (io, ii) = (
                AdjacencyIndex::parse(&out.index).unwrap(),
                AdjacencyIndex::parse(&inn.index).unwrap(),
            );
            let (a, b) = (
                Adjacency::new(&io, &out.data).unwrap(),
                Adjacency::new(&ii, &inn.data).unwrap(),
            );
            merge(&a, &b, &Memory::unlimited()).unwrap().0
        }
    };
    let expected = with_loops(
        if which == Which::In {
            &p.inn
        } else {
            &p.undirected
        },
        p,
    );
    assert!(lists == encode(&expected.offsets, &expected.targets).unwrap());
    expected
}

/// One adjacency in every storage the sources read, with its lists.
struct Stored {
    lists: Lists,
    stored: everygraph_fixtures::Stored,
}

fn store(lists: Lists) -> Stored {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("kernels-oracle");
    Stored {
        stored: everygraph_fixtures::Stored::new(&lists.offsets, &lists.targets, &dir),
        lists,
    }
}

/// Which adjacency a kernel reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Which {
    Out,
    In,
    Undirected,
}

/// The out- and in-adjacency that `k` reads on the graph of `p`: a call of the registry
/// reads a directed graph's undirected projection as the lists of an undirected graph.
fn adjacencies(k: &Kernel, p: &Projection) -> (Which, Which) {
    match k {
        Kernel::CoreNumber
        | Kernel::Degree
        | Kernel::Triangles
        | Kernel::TriangleTotal
        | Kernel::Clustering
        | Kernel::Transitivity => (Which::Undirected, Which::Undirected),
        Kernel::Wcc if !p.directed => (Which::Undirected, Which::Undirected),
        _ if !p.directed => (Which::Out, Which::Out),
        _ => (Which::Out, Which::In),
    }
}

/// Where the registry's answer to an oracle kernel is: a column or a fact of a call's
/// output.
#[derive(Clone, Copy, Debug)]
enum Part {
    Column(&'static str),
    Fact(&'static str),
}

/// The entry of the registry named `name`, selected by `flag`.
fn entry(name: &str, flag: Option<&str>) -> &'static Entry {
    everygraph_kernels::operations()
        .into_iter()
        .find(|e| e.name == name && e.flag == flag)
        .unwrap_or_else(|| panic!("no entry {name} {flag:?}"))
}

/// The call of the registry that answers `k`, and the part of its output that holds the
/// answer; `None` for a kernel with no entry yet (eigenvector centrality, SSSP). Each
/// reference of the oracle is independent of the registry, so this correspondence is
/// written here; [`every_entry_meets_a_reference`] fails for an entry that none reaches.
fn registered(k: &Kernel) -> Option<(Call, Part)> {
    let at = |name, flag, given: Vec<(&'static str, Value)>, part| {
        let call = entry(name, flag)
            .call(given)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        Some((call, part))
    };
    match k {
        Kernel::PageRank {
            damping,
            weighted,
            personalize,
        } => {
            let mut given = vec![
                ("damping", Value::Real(*damping)),
                ("tol", Value::Real(PAGERANK_TOL)),
                ("max_iter", Value::Count(PAGERANK_ITERATIONS)),
            ];
            if !personalize.is_empty() {
                given.push(("personalize", Value::Nodes(personalize.clone())));
            }
            if *weighted {
                given.push(("weight", Value::Choice("edges")));
            }
            at("pagerank", None, given, Part::Column("pagerank"))
        }
        Kernel::Wcc => at("components", None, vec![], Part::Column("component")),
        Kernel::Scc => at(
            "components",
            Some("strong"),
            vec![],
            Part::Column("component"),
        ),
        Kernel::CoreNumber => at("kcore", None, vec![], Part::Column("core")),
        Kernel::Triangles => at("triangles", None, vec![], Part::Column("triangles")),
        Kernel::TriangleTotal => at("triangles", None, vec![], Part::Fact("triangles_total")),
        Kernel::Clustering => at("triangles", None, vec![], Part::Column("clustering")),
        Kernel::Transitivity => at("triangles", None, vec![], Part::Fact("transitivity")),
        Kernel::Degree => at("degrees", None, vec![], Part::Column("degree")),
        Kernel::DegreeOut => at("degrees", None, vec![], Part::Column("out_degree")),
        Kernel::DegreeIn => at("degrees", None, vec![], Part::Column("in_degree")),
        Kernel::Bfs { source } => at(
            "bfs",
            None,
            vec![("source", Value::Node(*source))],
            Part::Column("distance"),
        ),
        _ => None,
    }
}

/// Every entry of the crate's registry answers a reference that the oracle checks on the
/// CI corpus, so that the oracle's runs reach it, but the clustering coefficient of a
/// directed graph: the oracle has no reference for it, and the LDBC test checks it
/// against Graphalytics' reference outputs (`tests/ldbc.rs`).
#[test]
fn every_entry_meets_a_reference() {
    let reached: Vec<&'static Entry> = entries(Tier::Ci)
        .iter()
        .flat_map(|e| &e.kernels)
        .filter_map(registered)
        .map(|(call, _)| call.entry())
        .collect();
    let elsewhere = [entry("triangles", Some("use_direction"))];
    for e in everygraph_kernels::operations() {
        let met = reached
            .iter()
            .chain(&elsewhere)
            .any(|r| std::ptr::eq(*r, e));
        assert!(
            met,
            "no reference of the oracle reaches {} {:?}",
            e.name, e.flag
        );
    }
}

/// The kernels as an oracle plug-in.
#[derive(Default)]
struct Kernels {
    /// The last graph's stored adjacencies.
    cache: Mutex<Vec<((String, Which), Arc<Stored>)>>,
}

impl Kernels {
    fn stored(&self, graph: &str, which: Which, p: &Projection) -> Arc<Stored> {
        let mut cache = self.cache.lock().unwrap();
        cache.retain(|((g, _), _)| g == graph);
        if let Some((_, s)) = cache.iter().find(|((_, w), _)| *w == which) {
            return s.clone();
        }
        let adj = match which {
            Which::Out => &p.out,
            Which::In => &p.inn,
            Which::Undirected => &p.undirected,
        };
        let lists = if p.directed && which != Which::Out {
            derived(which, p)
        } else {
            with_loops(adj, p)
        };
        let s = Arc::new(store(lists));
        cache.push(((graph.to_owned(), which), s.clone()));
        s
    }
}

/// The parent rule of `docs/api-sketch.md` § 2.12, checked from the analytic in-lists:
/// the smallest node one hop closer to the source with an edge to the node.
fn check_parents(p: &Projection, depth: &[u32], parent: &[u32]) -> Result<(), String> {
    for v in 0..p.len() {
        let want = match depth[v] {
            0 | UNREACHED => UNREACHED,
            d => p
                .inn
                .list(v)
                .iter()
                .copied()
                .filter(|&u| depth[u as usize] == d - 1)
                .min()
                .unwrap_or(UNREACHED),
        };
        if parent[v] != want {
            return Err(format!("bfs parent of {v}: {} vs {want}", parent[v]));
        }
    }
    Ok(())
}

/// `k` on the lists `out` and `inn`, the out- and in-adjacency of [`adjacencies`]: through
/// the call of its entry ([`registered`]) and the part of the output that holds the
/// answer, or by its kernel where it has no entry yet.
fn run_kernel<S: KernelSource>(
    out: &S,
    inn: &S,
    stored: (&Stored, &Stored),
    p: &Projection,
    kernel: &Kernel,
    config: &Config,
) -> Result<Output, String> {
    let memory = Memory::unlimited();
    let threads = NonZeroUsize::new(config.threads).unwrap();
    let settings = Settings {
        chunk_entries: config.chunk_entries,
        batch_entries: usize::try_from(config.chunk_entries.min(8192)).unwrap(),
        prefetch: config.regime != Regime::InMemory,
        alternate: config.regime == Regime::Stream,
    };
    let e = |e: everygraph_kernels::edge_map::Error| e.to_string();
    let weights = |s: &Stored| {
        let w = &s.lists.weight;
        NodeArray::try_from_fn(&memory, "weights", w.len(), |i| w[i]).map_err(|m| m.to_string())
    };
    let (w_out, w_in) = (weights(stored.0)?, weights(stored.1)?);
    // The lists of a directed graph, or of its projection read as an undirected graph.
    let directed = p.directed && adjacencies(kernel, p).0 != Which::Undirected;
    let result = EdgeMap::with_pair(out, inn, &memory, settings, |po, pi| {
        par::with_threads(threads, || match registered(kernel) {
            Some((call, part)) => {
                // A call gets the pairs' weights when it reads them, as the engine gives
                // it their events.
                let weighted = call
                    .needs(directed)
                    .is_ok_and(|n| n.reads(Representation::Events));
                let lanes = KernelInput {
                    inn: directed.then_some(&pi),
                    ..KernelInput::out(&po, directed)
                        .with_settings(settings)
                        .weighted([Some(&w_out), Some(&w_in)].map(|w| w.filter(|_| weighted)))
                };
                let output = call.run(&lanes, &memory).map_err(e)?;
                if let Kernel::Bfs { .. } = kernel {
                    let depth = ints(&output, "distance")?;
                    check_parents(p, &depth, &ints(&output, "parent")?)?;
                }
                answer(kernel, part, &output)
            }
            None => unregistered(&po, &pi, stored, p, kernel, config),
        })
        .map_err(|t| t.to_string())?
    });
    result.map_err(|e| e.to_string())?
}

/// The values of the column `name` of `output`, [`UNREACHED`] where it is null.
fn ints(output: &RunOutput, name: &str) -> Result<Vec<u32>, String> {
    let (_, column) = output
        .columns
        .iter()
        .find(|(n, _)| *n == name)
        .ok_or_else(|| format!("no column {name}"))?;
    let valid = output
        .valid
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v);
    let values = match column {
        Column::U32(x) | Column::Node(x) => x,
        other => return Err(format!("{name}: {other:?}")),
    };
    Ok((0..values.len())
        .map(|i| {
            if is_valid(valid, i) {
                values[i]
            } else {
                UNREACHED
            }
        })
        .collect())
}

/// The oracle's form of the answer to `k` in `part` of `output`. A numbering of components
/// is written with the smallest node of each as its label, the oracle's form.
fn answer(k: &Kernel, part: Part, output: &RunOutput) -> Result<Output, String> {
    let column = |name: &str| {
        let found = output.columns.iter().find(|(n, _)| *n == name);
        found
            .map(|(_, c)| c)
            .ok_or_else(|| format!("no column {name}"))
    };
    let fact = |name: &str| {
        let found = output.facts.iter().find(|(n, _)| *n == name);
        found
            .map(|(_, f)| *f)
            .ok_or_else(|| format!("no fact {name}"))
    };
    Ok(match (part, k) {
        (Part::Column(name), Kernel::Bfs { .. }) => Output::Ints(
            ints(output, name)?
                .into_iter()
                .map(|d| (d != UNREACHED).then_some(d.into()))
                .collect(),
        ),
        (Part::Column(name), Kernel::Wcc | Kernel::Scc) => {
            let Column::U32(number) = column(name)? else {
                return Err(format!("{name} is not a numbering"));
            };
            let mut smallest: Vec<Option<u32>> = vec![None; number.len()];
            let labels = (0..number.len() as u32).map(|v| {
                let first = &mut smallest[number[v as usize] as usize];
                *first.get_or_insert(v)
            });
            Output::Labels(labels.collect())
        }
        (Part::Column(name), _) => match column(name)? {
            Column::U32(x) => Output::Ints(x.iter().map(|&x| Some(x.into())).collect()),
            Column::U64(x) => Output::Ints(x.iter().map(|&x| Some(x)).collect()),
            Column::F64(x) => Output::Reals(x.iter().map(|&x| Some(x)).collect()),
            other => return Err(format!("{name}: {other:?}")),
        },
        (Part::Fact(name), _) => match fact(name)? {
            Fact::Count(x) => Output::Count(x),
            Fact::Real(x) => Output::Real(x),
            Fact::Bool(x) => return Err(format!("{name}: {x}")),
        },
    })
}

/// `k`, which has no entry yet, by its kernel on the plans `po` and `pi`.
fn unregistered<S: Source>(
    po: &EdgeMap<'_, '_, S>,
    pi: &EdgeMap<'_, '_, S>,
    stored: (&Stored, &Stored),
    p: &Projection,
    k: &Kernel,
    config: &Config,
) -> Result<Output, String> {
    let memory = Memory::unlimited();
    let e = |e: everygraph_kernels::edge_map::Error| e.to_string();
    match k {
        Kernel::Eigenvector { weighted } => {
            let g = PullLists {
                lists: pi,
                weights: match weighted {
                    true => Some(Weights::check(&stored.1.lists.weight).map_err(e)?),
                    false => None,
                },
                directed: p.directed,
            };
            let r = pagerank::eigenvector(&g, &EIGENVECTOR, &memory).map_err(e)?;
            Ok(Output::Reals(r.values.iter().map(|&x| Some(x)).collect()))
        }
        Kernel::Sssp { source } => {
            let costs = Weights::check(&stored.0.lists.cost).map_err(e)?;
            // What SSSP reserves stays within what it declares (`sssp::sssp`): 8
            // bytes a node, the frontier's two node sets, the buckets, a fusion queue
            // per worker, the tasks of the 35 node sets, and a round's long lists.
            let budget = Arc::new(Budget::unlimited());
            let held = Memory::from(Arc::clone(&budget));
            let d = sssp(po, costs, *source, &Sssp::default(), &held).map_err(e)?;
            let counts = Counts {
                nodes: p.n,
                entries: po.source().entries(),
                max_degree: (0..p.n).map(|v| po.source().degree(v)).max().unwrap_or(0),
                directed: p.directed,
                in_lists: false,
                weighted: false,
                workers: config.threads as u64,
            };
            let room = FUSE.min((p.n as usize).next_power_of_two());
            let queues = counts.workers * 16 * room as u64;
            let sets = Buckets::NODE_SETS + 2;
            let declared = 8 * u64::from(p.n)
                + sets * counts.node_set()
                + queues
                + set_tasks_bytes::<()>(p.n, sets)
                + counts.long_lists();
            if budget.peak() > declared {
                return Err(format!(
                    "sssp reserved {} B, declared {declared} B",
                    budget.peak()
                ));
            }
            Ok(Output::Reals((0..p.n).map(|v| d.get(v)).collect()))
        }
        _ => Err("unsupported".into()),
    }
}

impl KernelUnderTest for Kernels {
    fn name(&self) -> String {
        "everygraph-kernels".into()
    }

    fn supports(&self, kernel: &Kernel, _: &Case<'_>) -> bool {
        matches!(
            kernel,
            Kernel::PageRank { .. }
                | Kernel::Eigenvector { .. }
                | Kernel::Wcc
                | Kernel::Scc
                | Kernel::CoreNumber
                | Kernel::Triangles
                | Kernel::TriangleTotal
                | Kernel::Clustering
                | Kernel::Transitivity
                | Kernel::Degree
                | Kernel::DegreeOut
                | Kernel::DegreeIn
                | Kernel::Bfs { .. }
                | Kernel::Sssp { .. }
        )
    }

    fn configurations(&self) -> Vec<Config> {
        let sources = [
            (Storage::Raw, Regime::InMemory),
            (Storage::Compressed, Regime::InMemory),
            (Storage::Compressed, Regime::Mmap),
            (Storage::Compressed, Regime::Stream),
        ];
        Config::grid(
            &[1, 3, 8],
            &[64, 1 << 16],
            &[Storage::Raw, Storage::Compressed],
            &[Regime::InMemory, Regime::Mmap, Regime::Stream],
        )
        .into_iter()
        .filter(|c| sources.contains(&(c.storage, c.regime)))
        .collect()
    }

    fn run(&self, case: &Case<'_>, k: &Kernel, config: &Config) -> Result<Output, String> {
        let p = case.projection;
        let name = &case.graph.name;
        let (a, b) = adjacencies(k, p);
        let (so, si) = (self.stored(name, a, p), self.stored(name, b, p));
        let stored = (&*so, &*si);
        match (config.storage, config.regime) {
            (Storage::Raw, Regime::InMemory) => {
                run_kernel(&csr(&so)?, &csr(&si)?, stored, p, k, config)
            }
            (Storage::Compressed, Regime::Mmap) => {
                run_kernel(&mapped(&so)?, &mapped(&si)?, stored, p, k, config)
            }
            (Storage::Compressed, Regime::Stream) => {
                run_kernel(&streamed(&so)?, &streamed(&si)?, stored, p, k, config)
            }
            (Storage::Compressed, Regime::InMemory) => {
                run_kernel(&heap(&so)?, &heap(&si)?, stored, p, k, config)
            }
            _ => Err(format!("no source for {config:?}")),
        }
    }
}

fn csr(s: &Stored) -> Result<Raw<'_>, String> {
    Raw::new(&s.lists.offsets, &s.lists.targets).map_err(|e| e.to_string())
}

fn mapped(s: &Stored) -> Result<Compressed<'_>, String> {
    Compressed::mapped(s.stored.index(), s.stored.map()).map_err(|e| e.to_string())
}

fn heap(s: &Stored) -> Result<Compressed<'_>, String> {
    Ok(Compressed::new(s.stored.adjacency()))
}

fn streamed(s: &Stored) -> Result<Compressed<'_>, String> {
    Compressed::streamed(s.stored.index(), s.stored.file(), 0).map_err(|e| e.to_string())
}

/// One adjacency of a graph padded with what a view then removes: a padding node
/// before every three nodes and one at the end, with entries between padding nodes,
/// from padding to real nodes and back, and loops; with `pairs`, also entries between
/// real nodes that are not pairs of the graph. Padding entries weigh NaN, which a
/// kernel refuses: one that leaked through the view would show.
struct Padded {
    stored: Stored,
    /// Per padded node: whether it is a node of the graph.
    real: Vec<bool>,
    /// Per padded entry, with `pairs`: whether it is padding.
    padding: Option<Vec<bool>>,
}

/// `lists`, the adjacency `which` of the graph of `p`, padded (see [`Padded`]).
fn pad(lists: &Lists, which: Which, p: &Projection, pairs: bool) -> Padded {
    let n = p.n;
    let (mut real, mut id) = (Vec::new(), Vec::new());
    while id.len() < n as usize || real.last() != Some(&false) {
        let x = real.len() as u32;
        let is_real = !x.is_multiple_of(4) && id.len() < n as usize;
        if is_real {
            id.push(x);
        }
        real.push(is_real);
    }
    let junk: Vec<u32> = (0..real.len() as u32)
        .filter(|&x| !real[x as usize])
        .collect();
    // The padding, as directed pairs of padded ids.
    let mut extra = Vec::new();
    for (k, &j) in junk.iter().enumerate() {
        extra.push((j, j));
        if let Some(&next) = junk.get(k + 1) {
            extra.push((j, next));
        }
        if n > 0 {
            extra.push((j, id[k % n as usize]));
        }
    }
    for r in 0..n {
        extra.push((id[r as usize], junk[(r as usize * 7) % junk.len()]));
        let s = (r * 5 + 1) % n;
        if pairs && s != r && !p.undirected.has(r as usize, s) {
            extra.push((id[r as usize], id[s as usize]));
        }
    }
    let symmetric = !p.directed || which == Which::Undirected;
    let mut entries: Vec<(u32, u32, f64, f64, bool)> = Vec::new();
    for v in 0..n as usize {
        for e in lists.offsets[v] as usize..lists.offsets[v + 1] as usize {
            let t = id[lists.targets[e] as usize];
            entries.push((id[v], t, lists.weight[e], lists.cost[e], false));
        }
    }
    for &(a, b) in &extra {
        if which != Which::In || symmetric {
            entries.push((a, b, f64::NAN, f64::NAN, true));
        }
        if which == Which::In || symmetric {
            entries.push((b, a, f64::NAN, f64::NAN, true));
        }
    }
    entries.sort_by_key(|e| (e.0, e.1));
    entries.dedup_by_key(|e| (e.0, e.1));
    let mut offsets = vec![0_u64; real.len() + 1];
    for e in &entries {
        offsets[e.0 as usize + 1] += 1;
    }
    for v in 0..real.len() {
        offsets[v + 1] += offsets[v];
    }
    let padded = Lists {
        offsets,
        targets: entries.iter().map(|e| e.1).collect(),
        weight: entries.iter().map(|e| e.2).collect(),
        cost: entries.iter().map(|e| e.3).collect(),
    };
    Padded {
        stored: store(padded),
        real,
        padding: pairs.then(|| entries.iter().map(|e| e.4).collect()),
    }
}

/// A bitset of the `true`s of `flags`.
fn bits(flags: impl ExactSizeIterator<Item = bool>) -> NodeArray<u64> {
    let words = flags.len().div_ceil(64);
    let mut b = NodeArray::try_from_fn(&Memory::unlimited(), "test", words, |_| 0).unwrap();
    let words = b.as_mut_slice().unwrap();
    for (i, _) in flags.enumerate().filter(|(_, f)| *f) {
        words[i / 64] |= 1 << (i % 64);
    }
    b
}

/// The kernels through views of padded graphs (#93): each kernel runs on the view of
/// the padded out- and in-lists that removes the padding, as a mask and materialized,
/// which must give the same output. The oracle then checks it against the graph's
/// references, NetworkX's among them when the corpus is on disk.
#[derive(Default)]
struct Views {
    kernels: Kernels,
    padded: Mutex<Vec<((String, Which), Arc<Padded>)>>,
}

impl Views {
    fn padded(&self, graph: &str, which: Which, p: &Projection) -> Arc<Padded> {
        let mut cache = self.padded.lock().unwrap();
        cache.retain(|((g, _), _)| g == graph);
        if let Some((_, s)) = cache.iter().find(|((_, w), _)| *w == which) {
            return s.clone();
        }
        // A view that filters entries also drops the nodes left without one, so only a
        // graph in which every node has an entry gets padding between its own nodes.
        let pairs = (0..p.len()).all(|v| p.undirected.degree(v) > 0 || p.kept_loops(v) > 0);
        let lists = self.kernels.stored(graph, which, p);
        let s = Arc::new(pad(&lists.lists, which, p, pairs));
        cache.push(((graph.to_owned(), which), s.clone()));
        s
    }
}

/// `k` on the views of the padded `out` and `inn`, as a mask and materialized.
fn on_views<S: Source>(
    (out, inn): (&S, &S),
    pads: (&Padded, &Padded),
    stored: (&Stored, &Stored),
    p: &Projection,
    k: &Kernel,
    config: &Config,
) -> Result<Output, String>
where
    for<'v> View<'v, S>: KernelSource,
{
    let memory = Memory::unlimited();
    let e = |e: everygraph_kernels::edge_map::Error| e.to_string();
    let view = |s, pad: &Padded| {
        let kept = pad.padding.as_ref().map(|f| bits(f.iter().map(|x| !x)));
        View::new(
            s,
            &memory,
            Settings::default(),
            Some(bits(pad.real.iter().copied())),
            kept,
        )
    };
    let (mut vo, mut vi) = (view(out, pads.0).map_err(e)?, view(inn, pads.1).map_err(e)?);
    for (v, pad, real) in [(&vo, pads.0, stored.0), (&vi, pads.1, stored.1)] {
        let weights = &pad.stored.lists.weight;
        let w = v
            .gather(&memory, "test", |e| weights[e as usize])
            .map_err(e)?;
        let same = w
            .iter()
            .map(|x| x.to_bits())
            .eq(real.lists.weight.iter().map(|x| x.to_bits()));
        if v.nodes() != p.n || !same {
            return Err("the view of the padded graph is not the graph".into());
        }
    }
    let mask = run_kernel(&vo, &vi, stored, p, k, config)?;
    vo.materialize(&memory).map_err(e)?;
    vi.materialize(&memory).map_err(e)?;
    let materialized = run_kernel(&vo, &vi, stored, p, k, config)?;
    if mask == materialized {
        Ok(mask)
    } else {
        Err(format!(
            "mask {mask:?} against materialized {materialized:?}"
        ))
    }
}

impl KernelUnderTest for Views {
    fn name(&self) -> String {
        "everygraph-kernels on views".into()
    }

    fn supports(&self, kernel: &Kernel, case: &Case<'_>) -> bool {
        self.kernels.supports(kernel, case)
    }

    fn configurations(&self) -> Vec<Config> {
        let storages = [Storage::Raw, Storage::Compressed];
        Config::grid(&[1, 3], &[64, 1 << 16], &storages, &[Regime::InMemory])
    }

    fn run(&self, case: &Case<'_>, k: &Kernel, config: &Config) -> Result<Output, String> {
        let (p, name) = (case.projection, &case.graph.name);
        let (a, b) = adjacencies(k, p);
        let (so, si) = (
            self.kernels.stored(name, a, p),
            self.kernels.stored(name, b, p),
        );
        let (po, pi) = (self.padded(name, a, p), self.padded(name, b, p));
        let (pads, stored) = ((&*po, &*pi), (&*so, &*si));
        match config.storage {
            Storage::Raw => {
                let sources = (&csr(&po.stored)?, &csr(&pi.stored)?);
                on_views(sources, pads, stored, p, k, config)
            }
            Storage::Compressed => {
                let sources = (&mapped(&po.stored)?, &mapped(&pi.stored)?);
                on_views(sources, pads, stored, p, k, config)
            }
        }
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in a debug build; `oracle/run-ci.sh` (the oracle job) runs it in release"
)]
fn kernels_on_views_pass_the_oracle() {
    let (graphs, python) = graphs();
    let report = run(&Views::default(), &graphs, Options::default());
    let shown: Vec<String> = report
        .findings
        .iter()
        .take(20)
        .map(ToString::to_string)
        .collect();
    assert!(
        report.findings.is_empty(),
        "{} findings:\n{}",
        report.findings.len(),
        shown.join("\n")
    );
    assert!(report.checked > 3 * graphs.len(), "{report:?}");
    assert_eq!(report.runs, report.checked * 8);
    if python {
        assert!(
            report.python_comparisons > 0 && report.python_missing == 0,
            "{report:?}"
        );
    }
    eprintln!(
        "views: {} graphs, {} (graph, kernel) pairs, {} runs, {} Python comparisons, 0 findings",
        report.graphs, report.checked, report.runs, report.python_comparisons
    );
}

fn graphs() -> (Vec<Prepared>, bool) {
    match std::env::var_os("EVERYGRAPH_ORACLE_CORPUS") {
        Some(dir) => {
            let dirs = everygraph_oracle::exchange::list_corpus(dir.as_ref()).unwrap();
            (
                dirs.iter().map(|d| Prepared::load(d).unwrap()).collect(),
                true,
            )
        }
        None => (
            entries(Tier::Ci).into_iter().map(Prepared::new).collect(),
            false,
        ),
    }
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in a debug build; `oracle/run-ci.sh` (the oracle job) runs it in release"
)]
fn kernels_pass_the_oracle_under_every_configuration() {
    let (graphs, python) = graphs();
    let report = run(&Kernels::default(), &graphs, Options::default());
    let shown: Vec<String> = report
        .findings
        .iter()
        .take(20)
        .map(ToString::to_string)
        .collect();
    assert!(
        report.findings.is_empty(),
        "{} findings:\n{}",
        report.findings.len(),
        shown.join("\n")
    );
    assert!(report.checked > 3 * graphs.len(), "{report:?}");
    assert_eq!(report.runs, report.checked * 24);
    if python {
        assert!(
            report.python_comparisons > 0 && report.python_missing == 0,
            "{report:?}"
        );
    }
    eprintln!(
        "{} graphs, {} (graph, kernel) pairs, {} runs, {} Python comparisons, 0 findings",
        report.graphs, report.checked, report.runs, report.python_comparisons
    );
}
