// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The planner through `run::execute`, on the oracle's CI corpus:
//!
//! - every choice it can make — tier, regime, threads, read mode, advice — gives the
//!   bits of the in-memory run on raw arrays (ADR 0014), the mapped regime reading a
//!   memory map of a file and the streamed regime the file in its plan's read mode; a
//!   directed graph's operations read its in-lists as a graph file stores them, and its
//!   undirected projection, merged in memory;
//! - a plan's peak bounds what the run reserves, and at a budget of exactly the
//!   smallest budget it names the run fits, while one byte less is refused before any
//!   work; the smallest budget is the one of the fewest threads, and every forced choice
//!   names its own, at which its run completes within the ledger its plan counts;
//! - a session builds the raw copy only when a plan forces it, reads it in later
//!   searches, counts it in every later plan, drops it when it does not fit or belongs
//!   to another graph, and serves a kept result by the lookup the plan was made with;
//! - plan and error documents are valid against the closed schemas of
//!   `docs/ux-contract.md`, and neither form of a plan predicts a time (P-19);
//! - on synthetic counts up to 2^32 − 1 nodes and 2^40 entries, with no graph, a plan is
//!   monotone in the budget across every change of its choices, names a smallest budget
//!   S that runs while S − 1 does not, adds up its stages from their holders, and
//!   saturates no figure;
//! - the estimate of a run's record counts what the peak of the run's budget measures;
//! - a run or a build whose k-th reservation is refused, for every k, fails with the
//!   memory error, its ledger back at its start, with no result kept and no graph
//!   written; two calls at once in a ledger that fits one never fail during their run.

#![forbid(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::print_stderr,
    reason = "test code: small graphs; files for the mapped source and the schemas; the runs on real graphs print what they measured"
)]

use std::alloc::Global;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use everygraph_core::{
    AccessHint, Budget, ByteSource, Claim, Clock, FileBytes, InsufficientBudget, Kept, Memory,
    MemoryAccountant, MemoryKind, MemorySource, NoDirect, PROCESS_RESERVE, Pages, ReadError,
    ReadMode, Rounding, Storage, SystemMemory, par, reserve,
};
use everygraph_engine::planner::{
    self, Band, BuildInput, Cause, Change, Fixed, Force, GraphFacts, InLists, Machine, Origin,
    Plan, PlanHolder, Refusal, RefusedAt, Regime, Request, Stage, Tier, WayNote, advice,
};
use everygraph_engine::represent::in_lists_bound;
use everygraph_engine::run::{
    self, Call, Column, FileAdjacency, Follow, Output, RunError, Session, Table, execute,
    execute_then,
};
use everygraph_fixtures::encoded;
use everygraph_format::adjacency::{
    AdjacencyEvents, AdjacencyIndex, DegreeProfile, Encoded, encode, encode_events, merge,
};
use everygraph_format::container::{Container, Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_io::{FileRange, MmapSource};
use everygraph_kernels::edge_map::{EdgeMap, Error, Raw, Settings, blocks};
use everygraph_kernels::operation::{
    EntryValues, Fact, Holds, Representation, Shape, Usage, Value as Arg,
};
use everygraph_oracle::corpus::{Tier as Corpus, entries};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::tier::{TestTier, tier};
use proptest::prelude::*;
use serde_json::{Value, json};

#[path = "../../../everygraph-kernels/tests/support/mod.rs"]
mod support;

#[path = "../declared/mod.rs"]
mod declared;
use declared::{counting, rating};

#[path = "../schema/mod.rs"]
mod schema;
use schema::{check_schema, schema_errors};

mod admission;
mod bits;
mod builds;
mod checkpoints;
mod choices;
mod disk;
mod documents;
mod faults;
mod own;
mod properties;
mod read_mode;
mod real_graphs;
mod registry;
mod representations;
mod sessions;
mod stops;

/// Every `step`-th graph of the oracle's CI corpus, generated, with the graph of 2^21
/// sparse identifiers only where `large`: in a debug build it takes minutes, and it is the
/// one graph with more than 2^20 nodes, 4-byte gaps and reduction blocks above 64 nodes.
fn corpus(step: usize, large: bool) -> impl Iterator<Item = everygraph_oracle::graph::Graph> {
    use everygraph_oracle::generators::{Family, generate};
    everygraph_oracle::corpus::specs(Corpus::Ci)
        .into_iter()
        .filter(move |s| large || !matches!(s.family, Family::SparseIds { .. }))
        .step_by(step)
        .map(|s| generate(&s))
}

/// Bytes the session's raw copy holds, if it has one.
fn raw_bytes(session: &Session) -> Option<u64> {
    session
        .held()
        .find(|&(rep, _)| rep == Representation::Raw)
        .map(|(_, bytes)| bytes)
}

fn threads(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

/// A machine of 16 cores whose memory is not known, so that no budget is above it.
fn machine() -> Machine {
    Machine {
        cores: threads(16),
        hardware_threads: threads(32),
        memory: None,
        storage: Some(Storage {
            memory_backed: false,
            free_bytes: Some(1 << 40),
        }),
        pages: Rounding::NONE,
    }
}

/// The heap, whose large blocks a ledger counts in whole pages of 4 KiB, as it counts the
/// maps of a native build.
const WHOLE_PAGES: Pages = Pages::new("whole pages", &Global).with_rounding(|| Rounding {
    from: 1 << 17,
    page: 1 << 12,
});

/// The machine whose memory is `pages`.
fn machine_of(pages: Pages) -> Machine {
    Machine {
        pages: pages.rounding(),
        ..machine()
    }
}

type File = Container<MemorySource<Vec<u8>>>;

/// A graph file in memory whose graph is the adjacency `side`, with the identity the
/// build records, keeping the result `kept` of an operation.
fn graph_file(side: &Side, kept: Option<(&Call, &Table)>) -> File {
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    let data = side.data.as_slice().unwrap();
    w.add_section(
        "adjacency.out.index",
        Kind::ADJACENCY_INDEX,
        side.index.as_bytes(),
        None,
    )
    .unwrap();
    w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, data, None)
        .unwrap();
    // The identity, by which a session and a kept result know their graph. The events
    // of a multigraph are kept beside the file, so its file records none.
    if !side.index.has_events() {
        let record = Provenance::default();
        let memory = Memory::unlimited();
        identity::seal(&mut w, "provenance/ingest", record, true, &memory).unwrap();
    }
    if let Some((op, out)) = kept {
        let graph = w.graph_identity().unwrap();
        let memory = Memory::unlimited();
        run::store(
            &mut w,
            op,
            (graph, false),
            &Provenance::default(),
            out,
            &memory,
        )
        .unwrap();
    }
    w.commit().unwrap();
    Container::open(w.into_sink()).unwrap()
}

/// One adjacency of a test graph, encoded as a graph file holds it: its lists, its
/// index, and its data part in the heap and memory-mapped from a file.
struct Side {
    offsets: Vec<u64>,
    targets: Vec<u32>,
    index: AdjacencyIndex,
    data: MemorySource<Vec<u8>>,
    map: MmapSource,
    /// The data part as a file range, which a streamed plan reads in its read mode.
    part: FileRange,
    path: PathBuf,
}

impl Drop for Side {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Side {
    fn new(offsets: Vec<u64>, targets: Vec<u32>) -> Self {
        Self::of(offsets, targets, encode)
    }

    /// The in-adjacency of the out-lists `out`, built as the ingest builds it.
    fn inn(out: &Self) -> Self {
        let (offsets, targets) = support::in_lists(&out.offsets, &out.targets);
        Self::of(offsets, targets, |_, _| {
            let encoded = encode(&out.offsets, &out.targets)?;
            Ok::<_, everygraph_format::adjacency::EncodeError>(support::in_adjacency(&encoded))
        })
    }

    fn of<E: std::fmt::Debug>(
        offsets: Vec<u64>,
        targets: Vec<u32>,
        encoder: impl FnOnce(&[u64], &[u32]) -> Result<everygraph_format::adjacency::Encoded, E>,
    ) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let encoded = encoder(&offsets, &targets).unwrap();
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("kernels-planner");
        std::fs::create_dir_all(&dir).unwrap();
        let k = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{}-{k}.data", std::process::id()));
        std::fs::write(&path, &encoded.data).unwrap();
        Self {
            index: encoded.index,
            data: MemorySource::new(encoded.data),
            map: MmapSource::open(&path).unwrap(),
            part: FileRange::new(
                &std::fs::File::open(&path).unwrap(),
                0..std::fs::metadata(&path).unwrap().len(),
            )
            .unwrap(),
            path,
            offsets,
            targets,
        }
    }

    fn data(&self, mapped: bool) -> &(dyn ByteSource + Sync) {
        if mapped { &self.map } else { &self.data }
    }

    fn csr(&self) -> Raw<'_> {
        Raw::new(&self.offsets, &self.targets).unwrap()
    }
}

/// The lists of `offsets` and `targets`, encoded with the flag of an adjacency that
/// has a `.events` section, and that section, of `counts` events an entry.
fn counted(offsets: &[u64], targets: &[u32], counts: &[u64]) -> (Encoded, &'static [u8]) {
    let list = |at: &[u64]| targets[at[0] as usize..at[1] as usize].iter().copied();
    let lists = encoded(offsets.windows(2).map(list), true);
    let total = counts.iter().sum();
    let events = encode_events(targets.len() as u64, total, counts.iter().copied()).unwrap();
    (lists, Box::leak(events.into_boxed_slice()))
}

/// The events of an adjacency: the section, parsed, and its counts as weights.
struct Events {
    bytes: &'static [u8],
    parsed: AdjacencyEvents<'static>,
    weights: everygraph_core::NodeArray<f64>,
}

impl Events {
    fn of(bytes: &'static [u8], index: &AdjacencyIndex, counts: &[u64]) -> Self {
        let weights = everygraph_core::NodeArray::try_from_fn(
            &Memory::unlimited(),
            "weights",
            counts.len(),
            |i| counts[i] as f64,
        )
        .unwrap();
        Self {
            bytes,
            parsed: AdjacencyEvents::parse(bytes, index).unwrap(),
            weights,
        }
    }
}

/// A test graph as a graph file holds it: its out-adjacency and, for a directed graph,
/// its in-adjacency and the size of its in-lists, which the statistics keep when the
/// in-adjacency is left out; with the events of each when some pair repeats.
struct Stored {
    out: Side,
    inn: Option<Side>,
    in_size: Option<InLists>,
    events: [Option<Events>; 2],
    file: File,
    directed: bool,
}

/// The size of the lists of `side`: the in-lists of their transpose.
fn size(side: &Side) -> InLists {
    InLists {
        data_bytes: side.index.data_bytes(),
        max_degree: DegreeProfile::of(&side.index).max_degree(),
    }
}

impl Stored {
    fn new(offsets: Vec<u64>, targets: Vec<u32>, directed: bool) -> Self {
        let out = Side::new(offsets, targets);
        let inn = directed.then(|| Side::inn(&out));
        Self {
            file: graph_file(&out, None),
            in_size: inn.as_ref().map(size),
            inn,
            events: [None, None],
            out,
            directed,
        }
    }

    /// The graph whose lists are `lists`, each entry with its number of edges (some
    /// above 1), and, for a directed graph, its in-lists with the same counts.
    fn with_counts(lists: &[Vec<(u32, u64)>], directed: bool) -> Self {
        let csr = |lists: &[Vec<(u32, u64)>]| {
            let mut offsets = vec![0];
            let (mut targets, mut counts) = (Vec::new(), Vec::new());
            for list in lists {
                for &(t, c) in list {
                    targets.push(t);
                    counts.push(c);
                }
                offsets.push(targets.len() as u64);
            }
            (offsets, targets, counts)
        };
        let side = |lists: &[Vec<(u32, u64)>]| {
            let (offsets, targets, counts) = csr(lists);
            let (encoded, bytes) = counted(&offsets, &targets, &counts);
            let side = Side::of(offsets, targets, |_, _| {
                Ok::<_, std::convert::Infallible>(encoded)
            });
            let events = Events::of(bytes, &side.index, &counts);
            (side, events)
        };
        let (out, out_events) = side(lists);
        let (inn, in_events) = if directed {
            let mut back = vec![Vec::new(); lists.len()];
            for (u, list) in lists.iter().enumerate() {
                for &(v, c) in list {
                    back[v as usize].push((u as u32, c));
                }
            }
            let (side, events) = side(&back);
            (Some(side), Some(events))
        } else {
            (None, None)
        };
        Self {
            file: graph_file(&out, None),
            in_size: inn.as_ref().map(size),
            inn,
            events: [Some(out_events), in_events],
            out,
            directed,
        }
    }

    fn of(p: &Projection) -> Self {
        let adj = if p.directed { &p.out } else { &p.undirected };
        let l = support::with_loops(adj, p);
        assert_eq!(
            (l.weight.len(), l.cost.len()),
            (l.targets.len(), l.targets.len())
        );
        Self::new(l.offsets, l.targets, p.directed)
    }

    fn nodes(&self) -> u32 {
        self.out.index.nodes()
    }

    /// The lists, their data parts in the heap or `mapped` from the files.
    fn lists(&self, mapped: bool) -> FileAdjacency<'_, MemorySource<Vec<u8>>> {
        FileAdjacency {
            file: &self.file,
            index: &self.out.index,
            data: self.out.data(mapped).into(),
            stream: Some(&self.out.part),
            inn: self.inn.as_ref().map(|i| (&i.index, i.data(mapped).into())),
            events: [0, 1].map(|i| self.events[i].as_ref().map(|e| &e.parsed)),
            pairs: None,
            directed: self.directed,
        }
    }

    fn graph(&self) -> GraphFacts {
        let bytes = self.out.index.data_bytes();
        let graph = GraphFacts {
            directed: self.directed,
            ..GraphFacts::of(
                &self.out.index,
                &DegreeProfile::of(&self.out.index),
                Some("graphs/test.eg".into()),
                bytes,
                self.out.index.entries(),
            )
        }
        .with_in_size(self.in_size);
        let mut graph = match &self.inn {
            Some(inn) => graph.with_in(&inn.index, &DegreeProfile::of(&inn.index)),
            None => graph,
        };
        // The plan sees the data part cold, whatever the page cache holds of the test's
        // file, so that it does not depend on the state of the machine.
        graph.stored = Some(planner::Stored {
            cached: Some(0),
            ..planner::Stored::of(&self.out.part)
        });
        // A caller opens the events in the graph's budget, twice their section.
        graph.held += self
            .events
            .iter()
            .flatten()
            .map(|e| 2 * e.bytes.len() as u64)
            .sum::<u64>();
        graph
    }

    /// The weights of the entries of each adjacency, for `op` if it counts edges.
    fn weights(&self, op: &Call) -> [Option<&everygraph_core::NodeArray<f64>>; 2] {
        let counts = op
            .needs(self.directed)
            .is_ok_and(|n| n.reads(Representation::Events));
        [0, 1].map(|i| {
            self.events[i]
                .as_ref()
                .filter(|_| counts)
                .map(|e| &e.weights)
        })
    }

    /// The number of edges of the entries of each adjacency, for `op` if it reads them.
    fn edges(&self, op: &Call) -> [Option<Edges<'_>>; 2] {
        let counts = op
            .needs(self.directed)
            .is_ok_and(|n| n.reads(Representation::EdgeCounts));
        let events = self.events.each_ref().map(Option::as_ref);
        events.map(|e| e.filter(|_| counts).map(|e| Edges(&e.weights)))
    }

    /// The undirected projection of a directed graph: the sorted union of each node's
    /// two lists.
    fn projection(&self, inn: &Side) -> Side {
        let mut offsets = vec![0];
        let mut targets = Vec::new();
        for v in 0..self.nodes() as usize {
            let list =
                |s: &Side| s.targets[s.offsets[v] as usize..s.offsets[v + 1] as usize].to_vec();
            let mut union = list(&self.out);
            union.extend(list(inn));
            union.sort_unstable();
            union.dedup();
            targets.extend(union);
            offsets.push(targets.len() as u64);
        }
        Side::new(offsets, targets)
    }

    /// `op` on raw arrays in the heap, 1 thread, no budget: the reference. A directed
    /// graph's projection is merged here by sorting, its degrees counted on it.
    fn in_memory(&self, op: &Call) -> Result<Output, RunError> {
        let memory = Memory::unlimited();
        let edges = self.edges(op);
        let edges = edges
            .each_ref()
            .map(|e| e.as_ref().map(|e| e as &dyn EntryValues<u64>));
        let alone = |side: &Side, op: &Call, directed, weights, edges| {
            let csr = side.csr();
            EdgeMap::with(&csr, &memory, Settings::default(), |p| {
                let lanes = run::KernelInput::out(&p, directed).weighted([weights, None]);
                run::run(op, &lanes.counted([edges, None]), &memory)
            })
        };
        let weights = self.weights(op);
        par::with_threads(threads(1), || {
            let Some(inn) = self.inn.as_ref() else {
                return alone(&self.out, op, self.directed, weights[0], edges[0]);
            };
            let needs = op
                .needs(true)
                .map_err(|u| RunError::Unsupported(planner::CannotRun::Declared(u)))?;
            if needs.reads(Representation::Projection) {
                return self.on_projection(op, &self.projection(inn));
            }
            let (out, back) = (self.out.csr(), inn.csr());
            let mut output =
                EdgeMap::with_pair(&out, &back, &memory, Settings::default(), |o, i| {
                    let lanes = run::KernelInput {
                        inn: Some(&i),
                        ..run::KernelInput::out(&o, true).weighted(weights)
                    };
                    run::run(op, &lanes.counted(edges), &memory)
                })
                .unwrap()?;
            if needs.reads(Representation::Degrees) {
                let mut both = alone(&self.projection(inn), &degrees(), false, None, None)?;
                output
                    .columns
                    .push((Representation::DEGREE, both.columns.remove(0).1));
            }
            Ok(output)
        })
        .unwrap()
    }
}

/// The number of edges of each entry of an adjacency, held as its weights.
#[derive(Debug)]
struct Edges<'a>(&'a everygraph_core::NodeArray<f64>);

impl EntryValues<u64> for Edges<'_> {
    #[expect(clippy::cast_sign_loss, reason = "a number of edges")]
    fn read(&self, first: u64, out: &mut [u64]) -> Result<(), Error> {
        for (i, edges) in (first as usize..).zip(out) {
            *edges = self.0[i] as u64;
        }
        Ok(())
    }
}

/// A result as the tests compare them: its columns and its facts.
trait Bits {
    fn fact(&self, name: &str) -> Option<Fact>;
    fn values(&self) -> Vec<&Column>;
}

impl Bits for Output {
    fn fact(&self, name: &str) -> Option<Fact> {
        self.facts.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
    }
    fn values(&self) -> Vec<&Column> {
        self.columns.iter().map(|(_, c)| c).collect()
    }
}

impl Bits for Table {
    fn fact(&self, name: &str) -> Option<Fact> {
        Table::fact(self, name)
    }
    fn values(&self) -> Vec<&Column> {
        self.columns().map(|(_, c, _)| c).collect()
    }
}

/// Every value of every column, as bits, and the iteration facts.
fn bits(o: &impl Bits) -> Vec<u64> {
    let mut out = vec![
        match o.fact("iterations") {
            Some(Fact::Count(i)) => i,
            _ => u64::from(u32::MAX),
        },
        u64::from(o.fact("converged") == Some(Fact::Bool(true))),
    ];
    for column in o.values() {
        match column {
            Column::Node(values) | Column::U32(values) => {
                out.extend(values.segments().flatten().map(|&x| u64::from(x)));
            }
            Column::U64(values) => out.extend(values.segments().flatten().copied()),
            Column::I64(values) => {
                out.extend(values.segments().flatten().map(|x| x.cast_unsigned()));
            }
            Column::F64(values) => out.extend(values.segments().flatten().map(|x| x.to_bits())),
            Column::F32(values) => {
                out.extend(values.segments().flatten().map(|x| u64::from(x.to_bits())));
            }
            Column::Bool(values) => out.extend(values.segments().flatten().map(|&x| u64::from(x))),
        }
    }
    out
}

/// The call of `name` with `given`.
fn call(name: &str, given: Vec<(&str, Arg)>) -> Call {
    everygraph_engine::call(name, given).unwrap()
}

fn pagerank(precision: &'static str) -> Call {
    call("pagerank", vec![("precision", Arg::Choice(precision))])
}

fn search(source: u32, max_hops: Option<u32>, direction: &'static str) -> Call {
    let hops = max_hops.map_or(Arg::Unset, Arg::Count);
    call(
        "bfs",
        vec![
            ("source", Arg::Node(source)),
            ("max_hops", hops),
            ("direction", Arg::Choice(direction)),
        ],
    )
}

fn wcc() -> Call {
    call("components", Vec::new())
}

fn strong() -> Call {
    call("components", vec![("strong", Arg::Bool(true))])
}

fn kcore() -> Call {
    call("kcore", Vec::new())
}

fn degrees() -> Call {
    call("degrees", Vec::new())
}

/// Every call of every entry of the registry ([`Entry::variants`]), a search from the
/// middle node; none of a node on a graph without nodes.
///
/// [`Entry::variants`]: everygraph_kernels::operation::Entry::variants
fn operations(nodes: u32) -> Vec<Call> {
    everygraph_engine::operations()
        .into_iter()
        .flat_map(|e| e.variants(nodes / 2))
        .filter(|c| nodes > 0 || c.entry().params.iter().all(|p| p.default.is_some()))
        .collect()
}

fn request(memory: u64, force: Force) -> Request {
    Request {
        memory: Some((memory, Origin::Argument)),
        force,
        ..Request::default()
    }
}

/// Plans `op` under `budget` with `force` for `session`, on the machine of the pages of
/// `memory`, and runs it there; the mapped regime reads the memory maps. Each phase that
/// begins is named to `begin`.
fn planned_with(
    s: &Stored,
    op: &Call,
    budget: u64,
    force: Force,
    session: &mut Session,
    memory: &Memory,
    begin: &(dyn Fn(&'static str) + Sync),
) -> (Plan, Result<Vec<u64>, RunError>) {
    let heap = s.lists(false);
    let plan = planner::plan(
        op,
        &s.graph(),
        &machine_of(memory.pages()),
        &session.request(&heap, request(budget, force)),
    )
    .unwrap();
    let lists = s.lists(plan.regime() == Regime::Mapped);
    let out = execute(&plan, &lists, memory, session, &|p| begin(p.name), None).map(|o| {
        // A run reads in the read mode of its plan.
        if !plan.kept() {
            assert_eq!(o.run.read_mode, Some(plan.read_mode()), "{}", op.name());
        }
        bits(&o)
    });
    (plan, out)
}

/// As [`planned_with`], checking that the phases began in the plan's order.
fn planned_in(
    s: &Stored,
    op: &Call,
    budget: u64,
    force: Force,
    session: &mut Session,
    memory: &Memory,
) -> (Plan, Result<Vec<u64>, RunError>) {
    planned_in_with(s, op, budget, force, session, memory, &|_| {})
}

/// As [`planned_in`], naming each phase that begins to `begin` too.
fn planned_in_with(
    s: &Stored,
    op: &Call,
    budget: u64,
    force: Force,
    session: &mut Session,
    memory: &Memory,
    begin: &(dyn Fn(&'static str) + Sync),
) -> (Plan, Result<Vec<u64>, RunError>) {
    let began = Mutex::new(Vec::new());
    let begin = |name| {
        began.lock().unwrap().push(name);
        begin(name);
    };
    let (plan, out) = planned_with(s, op, budget, force, session, memory, &begin);
    if out.is_ok() && !plan.kept() {
        let names: Vec<&str> = plan.phases().iter().map(|p| p.name).collect();
        assert_eq!(began.into_inner().unwrap(), names, "{}", op.name());
    }
    (plan, out)
}

/// As [`planned_in`], in a budget of `budget` bytes of its own; with the budget's peak.
fn planned(
    s: &Stored,
    op: &Call,
    budget: u64,
    force: Force,
    session: &mut Session,
) -> (Plan, Result<Vec<u64>, RunError>, u64) {
    let (plan, out, accountant) = planned_budget(s, op, budget, force, session);
    (plan, out, accountant.budget.peak())
}

/// As [`planned`], with the run's own budget, which keeps the peak of each stage. The
/// reservations of a holder the plan has no bound for are kept apart from it
/// ([`Apart`]): its peak is the one the plan bounds.
fn planned_budget(
    s: &Stored,
    op: &Call,
    budget: u64,
    force: Force,
    session: &mut Session,
) -> (Plan, Result<Vec<u64>, RunError>, Arc<Apart>) {
    planned_budget_of(Pages::HEAP, s, op, budget, force, session)
}

/// As [`planned_budget`], in a budget of `pages`.
fn planned_budget_of(
    pages: Pages,
    s: &Stored,
    op: &Call,
    budget: u64,
    force: Force,
    session: &mut Session,
) -> (Plan, Result<Vec<u64>, RunError>, Arc<Apart>) {
    let machine = machine_of(pages);
    let plan = planner::plan(op, &s.graph(), &machine, &request(budget, force)).unwrap();
    // As Python does, the run's own budget is the budget less the reserve, and less what
    // the plan counts of the open graph (`held`), which the graph holds in its own.
    let accountant = Arc::new(Apart::new(
        Budget::new(plan.ledger().saturating_sub(s.graph().held)).with_pages(pages),
        plan.unbounded().map_or(&[][..], |(_, purposes)| purposes),
    ));
    let memory = Memory::from(Arc::clone(&accountant));
    let begin = |name| accountant.begin(name);
    let (plan, out) = planned_in_with(s, op, budget, force, session, &memory, &begin);
    (plan, out, accountant)
}

/// An accountant that keeps the reservations made under the purposes `aside` apart from
/// `budget`, so that the budget's peak is the peak of the others, and keeps that peak for
/// each stage of the run ([`Apart::begin`]).
#[derive(Debug)]
struct Apart {
    budget: Budget,
    aside: &'static [&'static str],
    apart: Budget,
    stages: Mutex<Stages>,
}

/// The peak of the budget in each stage that has ended, and in the one that runs.
#[derive(Debug, Default)]
struct Stages {
    ended: Vec<(&'static str, u64)>,
    running: Option<&'static str>,
    peak: u64,
}

impl Apart {
    fn new(budget: Budget, aside: &'static [&'static str]) -> Self {
        Self {
            budget,
            aside,
            apart: Budget::unlimited(),
            stages: Mutex::new(Stages::default()),
        }
    }

    fn of(&self, purpose: &str) -> &Budget {
        if self.aside.contains(&purpose) {
            &self.apart
        } else {
            &self.budget
        }
    }

    /// Ends the stage that runs, and starts `name`. What was reserved before the first
    /// stage counts in it.
    fn begin(&self, name: &'static str) {
        let mut stages = self.stages.lock().unwrap();
        if let Some(running) = stages.running {
            let peak = stages.peak;
            stages.ended.push((running, peak));
            stages.peak = self.budget.used();
        }
        stages.running = Some(name);
    }

    /// The budget's peak in each stage, in order.
    fn stage_peaks(&self) -> Vec<(&'static str, u64)> {
        let stages = self.stages.lock().unwrap();
        let mut peaks = stages.ended.clone();
        peaks.extend(stages.running.map(|name| (name, stages.peak)));
        peaks
    }
}

impl MemoryAccountant for Apart {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        // One reservation at a time, so that each stage's peak is exact.
        let mut stages = self.stages.lock().unwrap();
        self.of(purpose).try_reserve(purpose, kind, bytes)?;
        stages.peak = stages.peak.max(self.budget.used());
        Ok(())
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        let _one = self.stages.lock().unwrap();
        self.of(purpose).release(purpose, kind, bytes);
    }

    fn available(&self) -> u64 {
        self.budget.available()
    }

    fn pages(&self) -> Pages {
        self.budget.pages()
    }
}

/// A data part that keeps the advice it was given.
struct Advised<'a>(&'a (dyn ByteSource + Sync), Mutex<Vec<AccessHint>>);

impl<'a> Advised<'a> {
    fn new(data: &'a (dyn ByteSource + Sync)) -> Self {
        Self(data, Mutex::default())
    }
}

impl ByteSource for Advised<'_> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.0.read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        self.0.as_slice()
    }

    fn advise(&self, _: Range<u64>, hint: AccessHint) {
        self.1.lock().unwrap().push(hint);
    }
}

/// What [`Hooked`] does at each reservation of its run, which holds `run`, and once the
/// run gives back what its plan claims no more.
trait Hook: Send + Sync {
    /// Refuses the reservation, or lets it go to `run`.
    fn before(
        &self,
        run: &Budget,
        purpose: &'static str,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let _ = (run, purpose, bytes);
        Ok(())
    }

    /// Sees `run` once it has the reservation.
    fn after(&self, run: &Budget) {
        let _ = run;
    }

    /// The claim of the run is that of what it counted at its checkpoint.
    fn counted(&self) {}
}

/// An accountant that gives every call to `run`, and tells `hook`.
struct Hooked<H> {
    run: Arc<Budget>,
    hook: H,
}

impl<H: Hook> Hooked<H> {
    fn new(run: Arc<Budget>, hook: H) -> Arc<Self> {
        Arc::new(Self { run, hook })
    }

    /// Its accountant, as a run takes it.
    fn memory(self: &Arc<Self>) -> Memory
    where
        H: 'static,
    {
        Memory::new(Arc::clone(self) as Arc<dyn MemoryAccountant>)
    }
}

impl<H: Hook> MemoryAccountant for Hooked<H> {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        self.hook.before(&self.run, purpose, bytes)?;
        self.run.try_reserve(purpose, kind, bytes)?;
        self.hook.after(&self.run);
        Ok(())
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        self.run.release(purpose, kind, bytes);
    }

    fn available(&self) -> u64 {
        self.run.available()
    }

    fn pages(&self) -> Pages {
        self.run.pages()
    }

    fn trim_claim(&self, claim: Claim) {
        self.run.trim_claim(claim);
        self.hook.counted();
    }

    fn raise_to(&self, bytes: u64) {
        self.run.raise_to(bytes);
    }
}

/// The hook of a run or a build whose `fail`-th reservation is refused (the
/// out-of-memory test of `SQLite`).
#[derive(Debug)]
struct Failing {
    fail: u64,
    asked: AtomicU64,
}

impl Failing {
    /// The accountant of a run in `run` whose `fail`-th reservation is refused.
    fn new(run: Arc<Budget>, fail: u64) -> Arc<Hooked<Self>> {
        let asked = AtomicU64::new(0);
        Hooked::new(run, Self { fail, asked })
    }

    /// Whether the reservation to refuse was asked for.
    fn failed(&self) -> bool {
        self.asked.load(Ordering::Relaxed) >= self.fail
    }
}

impl Hook for Failing {
    fn before(
        &self,
        _: &Budget,
        purpose: &'static str,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        if self.asked.fetch_add(1, Ordering::Relaxed) + 1 == self.fail {
            return Err(InsufficientBudget::new(purpose, bytes, 0));
        }
        Ok(())
    }
}

/// Each phase a run went through, as `accountant` measured it, held no more than the plan
/// counts for its stage in the ledger, and its elastic holders' most beside, with `held`
/// bytes of the open graph beside it: a build is a stage, and the kernel's phase, the
/// last, is every stage of its work, so it held no more than the largest.
fn check_stages(plan: &Plan, accountant: &Apart, held: u64, what: &str) {
    let peaks = accountant.stage_peaks();
    let ran: Vec<&str> = peaks.iter().map(|(name, _)| *name).collect();
    let phases: Vec<&str> = plan.phases().iter().map(|p| p.name).collect();
    assert_eq!(ran, phases, "{what}");
    let counted = |stage: &Stage| {
        let (_, ledger) = stage.holders.split_last().unwrap();
        let most = |h: &planner::PlanHolder| match h.most {
            Some(most) if h.elastic => most,
            _ => h.planned(),
        };
        ledger.iter().map(most).fold(0, u64::saturating_add)
    };
    let of_run = plan.stages().iter().filter(|s| s.name != "opening");
    let mut stages = of_run.map(counted);
    for (i, (name, peak)) in peaks.iter().enumerate() {
        let counted = if i + 1 < peaks.len() {
            stages.next()
        } else {
            stages.by_ref().max()
        };
        let counted = counted.unwrap_or_else(|| panic!("{what}: no stage of {name}"));
        assert!(
            peak + held <= counted,
            "{what}: phase {name} reserved {peak} beside {held}, planned {counted}"
        );
    }
}

const PLENTY: u64 = 1 << 40;

/// Checks one graph: every forced choice against the reference, the plan's peak, and
/// the smallest budget. A raw copy holds the out-lists only, so an operation that reads
/// the in-lists is refused on it.
fn check(name: &str, s: &Stored) -> usize {
    check_against(name, s, s)
}

/// As [`check`], with the bits of the same graph held as `full`, a file with its in-lists
/// where `s` lacks them; a call that gives more with in-lists is checked against `s`.
/// Four calls are checked at once: on the graph of 2^21 sparse identifiers they take
/// minutes one after the other, and each holds its own runs' memory.
fn check_against(name: &str, s: &Stored, full: &Stored) -> usize {
    const AT_ONCE: usize = 4;
    let calls = operations(s.nodes());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let checks: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                scope.spawn(|| {
                    let mut checked = 0;
                    while let Some(op) = calls.get(next.fetch_add(1, Ordering::Relaxed)) {
                        checked += check_call(name, s, full, op);
                    }
                    checked
                })
            })
            .collect();
        let checked = checks.into_iter().map(|check| match check.join() {
            Ok(checked) => checked,
            Err(panic) => std::panic::resume_unwind(panic),
        });
        checked.sum()
    })
}

/// [`check_against`] for one call; 0 for a call that the graph does not support.
fn check_call(name: &str, s: &Stored, full: &Stored, op: &Call) -> usize {
    let gives_more = op
        .needs(s.directed)
        .is_ok_and(|n| n.get(Representation::InLists) == Usage::Reads);
    let reference = if gives_more {
        s.in_memory(op)
    } else {
        full.in_memory(op)
    };
    if let Err(RunError::Unsupported(_)) = reference {
        let plan = planner::plan(
            op,
            &s.graph(),
            &machine(),
            &request(PLENTY, Force::default()),
        )
        .unwrap();
        assert_eq!(
            plan.refusal().map(|r| r.error),
            Some("Unsupported"),
            "{name}"
        );
        return 0;
    }
    let reference = bits(&reference.unwrap_or_else(|e| panic!("{name} {}: {e}", op.name())));
    let needs = op.needs(s.directed).unwrap();
    // In-lists the file lacks are built, in memory: neither a raw copy nor a stream
    // can read them.
    let builds = s.directed && s.inn.is_none() && needs.requires_in();
    let no_raw = (s.inn.is_some() && needs.reads_in()) || builds;
    let no_stream = (s.inn.is_some()
        && (needs.reads(Representation::Projection) || needs.reads(Representation::InLists)))
        || builds;
    for tier in [Tier::Compressed, Tier::Raw] {
        for regime in [Regime::InMemory, Regime::Mapped, Regime::Streamed] {
            // A stream reads buffered on one thread and direct on three.
            for (t, read_mode) in [(1, ReadMode::Buffered), (3, ReadMode::Direct)] {
                let force = Force {
                    tier: Some(tier),
                    regime: Some(regime),
                    threads: Some(threads(t)),
                    read_mode: Some(read_mode),
                    ..Force::default()
                };
                let (plan, got, accountant) =
                    planned_budget(s, op, PLENTY, force, &mut Session::new());
                let peak = accountant.budget.peak();
                let refused = (tier, regime) == (Tier::Raw, Regime::Streamed)
                    || (tier == Tier::Raw && no_raw)
                    || (regime == Regime::Streamed && no_stream);
                if refused {
                    let r = plan.refusal().map(|r| r.error);
                    assert_eq!(r, Some("Unsupported"), "{name} {}", op.name());
                    assert!(matches!(got, Err(RunError::Refused(_))) && peak == 0);
                    continue;
                }
                let got = got.unwrap_or_else(|e| panic!("{name} {}: {e}", op.name()));
                assert!(
                    got == reference || !op.deterministic(),
                    "{name} {} {tier:?} {regime:?} {t}",
                    op.name()
                );
                // The run stays within the plan's ledger, stage by stage, and its
                // elastic holders (strong components' pairs) within their most.
                let what = format!("{name} {} {tier:?} {regime:?} {t} threads", op.name());
                let ledger = most_ledger(&plan);
                assert!(
                    peak + s.graph().held <= ledger,
                    "{what}: reserved {peak}, planned {ledger}"
                );
                check_stages(&plan, &accountant, s.graph().held, &what);
                // The same choice on one thread, at the smallest budget it names.
                if plan.bounded() && t == 1 {
                    named_budget_runs(&what, s, op, force, &reference);
                }
            }
        }
    }
    // The smallest budget runs; a byte less than what admits the call is refused before any
    // reservation, naming it.
    let smallest = smallest_budget(s, op);
    let (plan, _, _) = planned(s, op, smallest, Force::default(), &mut Session::new());
    assert!(plan.fits(), "{name} {}", op.name());
    let below = plan.counting_bytes() - 1;
    if plan.bounded() {
        let what = format!("{name} {}", op.name());
        let named = named_budget_runs(&what, s, op, Force::default(), &reference);
        assert_eq!(named, smallest, "{what}");
    }
    let (plan, got, peak) = planned(s, op, below, Force::default(), &mut Session::new());
    let r = plan.refusal().expect("refused");
    let named = plan.bounded().then_some(smallest);
    assert_eq!(enough(r), named);
    assert!(
        matches!(got, Err(RunError::Refused(_))) && peak == 0,
        "{name}"
    );
    1
}

/// The smallest budget of `op` on `s`: the one of a single thread, on the map or, where a
/// scan's stream needs less (it does not read the data part through the map), on that
/// stream.
fn smallest_budget(s: &Stored, op: &Call) -> u64 {
    let plan =
        |budget, force| planner::plan(op, &s.graph(), &machine(), &request(budget, force)).unwrap();
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let on = |regime| {
        let regime = Some(regime);
        plan(1, Force { regime, ..one }).peak_bytes()
    };
    let on_map = on(Regime::Mapped);
    if plan(1, Force::default()).regime() != Regime::Streamed {
        return on_map;
    }
    let on_stream = on(Regime::Streamed);
    assert!(on_stream < on_map, "{}", op.name());
    on_stream
}

/// The budget that `refusal` says is enough: the smallest that works, or with a count ahead
/// the one that works whatever it counts.
fn enough(refusal: &Refusal) -> Option<u64> {
    let smallest = refusal.shortfall.as_ref()?.smallest_budget_bytes;
    let mut ways = refusal.ways_forward.iter();
    let sure = || ways.find(|w| w.note == WayNote::Enough(None))?.needs_bytes;
    smallest.or_else(sure)
}

/// The refusal of `op` on `s` with `force` names a budget that is [`enough`], and so does the
/// refusal a byte below what admits the call: that budget, or for a call with a checkpoint
/// what it holds until then. At that budget the run completes with the bits `reference`,
/// and each of its stages holds no more than the plan counts for it in the ledger. All of
/// it on [`WHOLE_PAGES`] too, where the plan names a budget of its own: what the pages add
/// can hide an array that a plan does not count, or be what it does not count. Returns the
/// budget without them.
fn named_budget_runs(what: &str, s: &Stored, op: &Call, force: Force, reference: &[u64]) -> u64 {
    let on = |pages| named_budget_runs_on(pages, what, s, op, force, reference);
    let (exact, _) = (on(Pages::HEAP), on(WHOLE_PAGES));
    exact
}

/// [`named_budget_runs`] in a budget of `pages`.
fn named_budget_runs_on(
    pages: Pages,
    what: &str,
    s: &Stored,
    op: &Call,
    force: Force,
    reference: &[u64],
) -> u64 {
    let what = &format!("{what} on the pages of the {}", pages.name());
    let machine = machine_of(pages);
    let named = |budget| {
        let plan = planner::plan(op, &s.graph(), &machine, &request(budget, force)).unwrap();
        plan.refusal().and_then(enough)
    };
    let smallest = named(1).unwrap_or_else(|| panic!("{what}: a refusal that names no budget"));
    let mut session = Session::new();
    let (plan, got, accountant) = planned_budget_of(pages, s, op, smallest, force, &mut session);
    assert_eq!(named(plan.counting_bytes() - 1), Some(smallest), "{what}");
    assert!(plan.fits(), "{what} at {smallest}");
    let got = got.unwrap_or_else(|e| panic!("{what} at its smallest budget {smallest}: {e}"));
    assert!(
        got == reference || !op.deterministic(),
        "{what} at {smallest}"
    );
    let (held, ledger) = (s.graph().held, most_ledger(&plan));
    let peak = accountant.budget.peak();
    assert!(
        peak + held <= ledger,
        "{what}: reserved {peak}, planned {ledger}"
    );
    check_stages(&plan, &accountant, held, what);
    smallest
}

/// The most a run of `plan` holds in its ledger: what the plan counts, and what its
/// elastic holders take beyond their least ([`Plan::high_bytes`]), within the budget
/// less the reserve.
fn most_ledger(plan: &Plan) -> u64 {
    let high = plan.high_bytes().unwrap_or(plan.peak_bytes());
    (high - plan.reserve()).min(plan.ledger())
}

/// A directed graph of `n` nodes with `m` seeded arcs, a kept loop, and every arc
/// sorted into its list.
fn directed(n: u32, m: usize, seed: u64) -> Stored {
    let mut x = seed;
    let mut next = || {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (x >> 33) as u32 % n
    };
    let mut lists = vec![Vec::new(); n as usize];
    for _ in 0..m {
        let (u, v) = (next(), next());
        lists[u as usize].push(v);
    }
    lists[1].push(1);
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for mut l in lists {
        l.sort_unstable();
        l.dedup();
        targets.extend(l);
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, true)
}

/// A directed band of `n` nodes, each `v` listing `v + 1 … v + 5`, in a file without its
/// in-adjacency: its in-lists, as the statistics count them, take far fewer bytes than
/// their bound.
fn band(n: u32) -> Stored {
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for v in 0..n {
        targets.extend((v + 1..=v.saturating_add(5)).take_while(|&t| t < n));
        offsets.push(targets.len() as u64);
    }
    let mut s = Stored::new(offsets, targets, true);
    s.inn = None;
    s
}

/// The edge list `text` built into a graph file by the ingest, with its in-adjacency or
/// not; and the same file without its `.stats` sections.
fn built(text: &str, directed: bool, in_adjacency: bool) -> [Vec<u8>; 2] {
    use everygraph_ingest::build::{self, BuildOptions, GraphOptions, IN_STATS, OUT_STATS};
    let reader = everygraph_ingest::text::TextReader::open_within(
        MemorySource::new(text.as_bytes()),
        &everygraph_ingest::text::TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let graph = GraphOptions {
        directed,
        ..GraphOptions::default()
    };
    let mut options = BuildOptions::new(graph, threads(1));
    options.in_adjacency = in_adjacency;
    let memory = Memory::unlimited();
    let sink = MemorySource::new(Vec::new());
    let scratch = everygraph_ingest::ids::MemoryScratch;
    let with = build::build(&reader, &options, &memory, &scratch, sink, &build::Silent)
        .unwrap()
        .commit(Provenance::default())
        .unwrap()
        .0
        .into_inner();
    let mut w = Writer::update(MemorySource::new(with.clone())).unwrap();
    for name in [OUT_STATS, IN_STATS] {
        if w.get(name).is_some() {
            w.remove(name).unwrap();
        }
    }
    w.commit().unwrap();
    [with, w.into_sink().into_inner()]
}

/// The planner's view of the open graph file `file` of `bytes` bytes, as Python opens
/// it: its indexes and the statistics of its adjacencies.
fn view<S: ByteSource + Sync>(file: &everygraph_ingest::graph::Graph<S>, bytes: u64) -> GraphFacts {
    let memory = Memory::unlimited();
    let stats = file.stats(&memory).unwrap();
    let mut graph = GraphFacts {
        directed: file.directed(),
        ..GraphFacts::of(
            file.index(),
            &stats.profile,
            Some("graphs/built.eg".into()),
            bytes,
            file.edges(),
        )
    }
    .with_in_size(stats.in_lists);
    if let (Some(index), Some(inn)) = (file.in_index(), file.in_stats(&memory).unwrap()) {
        graph = graph.with_in(index, &inn.profile);
    }
    graph
}

/// A star of `n` nodes: node 0 lists every other node.
fn star(n: u32) -> Stored {
    let mut offsets = vec![0_u64];
    let mut targets = Vec::new();
    for v in 0..n {
        if v == 0 {
            targets.extend(1..n);
        } else {
            targets.push(0);
        }
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, false)
}

/// A path of `n` nodes.
fn path(n: u32) -> Stored {
    let mut offsets = vec![0_u64];
    let mut targets = Vec::new();
    for v in 0..n {
        if v > 0 {
            targets.push(v - 1);
        }
        if v + 1 < n {
            targets.push(v + 1);
        }
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, false)
}

/// A square grid of `side` nodes a side: like a road graph, of low degree, with a
/// diameter that grows with its nodes' root.
fn grid(side: u32) -> Stored {
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for v in 0..side * side {
        let (row, col) = (v / side, v % side);
        targets.extend((row > 0).then(|| v - side));
        targets.extend((col > 0).then(|| v - 1));
        targets.extend((col + 1 < side).then(|| v + 1));
        targets.extend((row + 1 < side).then(|| v + side));
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, false)
}

/// Planted communities: `blocks` blocks of `size` nodes, about `inside` seeded edges a
/// node within its block and one to anywhere, both ways in sorted lists.
fn planted(blocks: u32, size: u32, inside: u32, seed: u64) -> Stored {
    let n = blocks * size;
    let mut x = seed;
    let mut next = |below: u32| {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (x >> 33) as u32 % below
    };
    let mut lists = vec![Vec::new(); n as usize];
    for u in 0..n {
        let block = u / size * size;
        for _ in 0..inside / 2 {
            let v = block + next(size);
            lists[u as usize].push(v);
            lists[v as usize].push(u);
        }
        let v = next(n);
        lists[u as usize].push(v);
        lists[v as usize].push(u);
    }
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for mut l in lists {
        l.sort_unstable();
        l.dedup();
        targets.extend(l);
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, false)
}

/// `n` directed cycles of three nodes, each with an edge to the next: `n` strong
/// components, whose searches find pairs of many parts at a time.
fn cycles(n: u32) -> Stored {
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for first in (0..n).map(|c| 3 * c) {
        for list in [&[first + 1, first + 3][..], &[first + 2], &[first]] {
            targets.extend(list.iter().filter(|&&v| v < 3 * n));
            offsets.push(targets.len() as u64);
        }
    }
    Stored::new(offsets, targets, true)
}

fn small() -> Stored {
    // Two triangles joined by an edge, and an isolated node.
    let lists: [&[u32]; 7] = [
        &[1, 2],
        &[0, 2],
        &[0, 1, 3],
        &[2, 4, 5],
        &[3, 5],
        &[3, 4],
        &[],
    ];
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for l in lists {
        targets.extend_from_slice(l);
        offsets.push(targets.len() as u64);
    }
    Stored::new(offsets, targets, false)
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// What says the work of the step `name` of the plan document of `plan`, if it has that
/// step (`how`): what `explain` writes beside it.
fn step(plan: &Plan, name: &str) -> Option<Value> {
    let doc = json(&plan.to_json());
    let steps = doc["steps"].as_array()?;
    let step = steps.iter().find(|s| s["step"] == name)?;
    Some(step["how"].clone())
}

/// Lists of `n` nodes from `m` seeded arcs (both ways when not `directed`), each pair
/// with the number of its arcs, a loop at node 1 among them.
fn multigraph(n: u32, m: usize, seed: u64, directed: bool) -> Vec<Vec<(u32, u64)>> {
    let mut x = seed;
    let mut next = || {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (x >> 33) as u32 % n
    };
    let mut pairs = BTreeMap::new();
    let mut add = |u: u32, v: u32| {
        *pairs.entry((u, v)).or_insert(0_u64) += 1;
        if !directed && u != v {
            *pairs.entry((v, u)).or_insert(0) += 1;
        }
    };
    for _ in 0..m {
        let (u, v) = (next(), next());
        add(u, v);
        // A pair in three of every four arcs repeats.
        if next() % 4 != 0 {
            add(u, v);
        }
    }
    add(1, 1);
    let mut lists = vec![Vec::new(); n as usize];
    for ((u, v), c) in pairs {
        lists[u as usize].push((v, c));
    }
    lists
}

/// A graph of these counts, as a file's index gives them; nothing is read. Its data part
/// takes 2 bytes an entry and 1 a node, its index 1 byte a node.
fn counted_graph(
    nodes: u32,
    entries: u64,
    max_degree: u32,
    directed: bool,
    in_lists: bool,
) -> GraphFacts {
    let n = u64::from(nodes);
    let data_bytes = entries.saturating_mul(2).saturating_add(n);
    let in_lists = (directed && in_lists).then_some(planner::InLists {
        data_bytes,
        max_degree,
    });
    GraphFacts {
        path: Some("graphs/counts.eg".into()),
        bytes: data_bytes.saturating_mul(2).saturating_add(n),
        nodes,
        edges: entries,
        entries,
        data_bytes,
        max_degree,
        directed,
        repeats: false,
        kept: false,
        held: n * (1 + u64::from(in_lists.is_some())),
        opened: 0,
        inn: in_lists,
        in_size: in_lists_bound(nodes, entries),
        // Not known: the bound of the entries holds.
        asked: None,
        union_growth: u64::MAX,
        hints: everygraph_engine::hints::Hints::default(),
        times: false,
        in_memory: false,
        read_only: false,
        table_bytes: 0,
        stored: None,
    }
}

/// Graphs of up to 2^32 − 1 nodes and 2^40 entries, with a longest list between the
/// average and every node, and a file that holds its in-lists or not.
fn counts() -> impl Strategy<Value = GraphFacts> {
    let nodes = prop_oneof![1..200_u32, 1..=u32::MAX];
    (
        nodes,
        0..=1_u64 << 40,
        0..=1024_u64,
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(nodes, entries, longest, directed, in_lists, repeats)| {
            let n = u64::from(nodes);
            let entries = entries % (n.saturating_mul(n).min(1 << 40) + 1);
            let average = entries.div_ceil(n);
            let most = entries.min(n);
            let max_degree = average + (most - average) * longest / 1024;
            GraphFacts {
                repeats,
                ..counted_graph(nodes, entries, max_degree as u32, directed, in_lists)
            }
        })
}

/// The ledger of a process that holds its own part of the reserve and `held` bytes for an
/// open graph, as Python's does.
fn process(limit: u64, held: u64) -> Arc<Budget> {
    let root = Arc::new(Budget::new(limit));
    for (purpose, bytes) in [("the process itself", PROCESS_RESERVE), ("a graph", held)] {
        root.try_reserve(purpose, MemoryKind::Anonymous, bytes)
            .unwrap();
    }
    root
}

/// Pages whose process has freed more blocks than any budget has room for: a root of them
/// has blocks given back at each reservation, and `0` is what it left them the last time.
struct Full(AtomicU64);

impl Full {
    const FREED: u64 = 1 << 60;

    const fn new() -> Self {
        Self(AtomicU64::new(Self::FREED))
    }

    /// The bytes of the blocks that the root's room holds.
    fn left(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl Kept for Full {
    fn bytes(&self) -> u64 {
        Self::FREED
    }

    fn give_back(&self, bytes: u64) {
        self.0.store(Self::FREED - bytes, Ordering::Relaxed);
    }
}

/// Checks after each reservation of a run or a build on one thread, which holds `files`
/// through the system, that what it and `beside` hold in the ledger, the blocks that
/// `pages` keep and the whole reserve of what it holds are within `budget`.
struct WithinBudget {
    budget: u64,
    pages: &'static Full,
    beside: u64,
    files: FileBytes,
    seen: AtomicU64,
}

impl WithinBudget {
    fn check(&self, ledger: u64, threads: usize) {
        let (kept, outside) = (self.pages.left(), reserve(threads, self.files, ledger));
        assert!(
            ledger + kept + outside <= self.budget,
            "{ledger} in the ledger, {kept} of freed blocks and a reserve of {outside} in a \
             budget of {}",
            self.budget
        );
    }
}

impl Hook for WithinBudget {
    fn after(&self, run: &Budget) {
        self.seen.fetch_add(1, Ordering::Relaxed);
        self.check(run.used() + self.beside, 1);
    }
}

/// The raw tier, forced: the run decodes the copy first.
fn raw_tier() -> Force {
    Force {
        tier: Some(Tier::Raw),
        ..Force::default()
    }
}

/// The representations a session keeps that `plan` counts beside its run.
fn beside(plan: &Plan) -> Vec<&'static str> {
    let kept = |h: &&planner::PlanHolder| h.reclaimable && !h.elastic;
    let phase = plan.stages().last().into_iter();
    phase
        .flat_map(|s| s.holders.iter().filter(kept).map(|h| h.name))
        .collect()
}

/// The input of a build of `rows` random rows of `nodes` identifiers, read in blocks of
/// `block` bytes, and its text: text identifiers `n<i>` when `text` is set, else integers.
fn build_keys(
    rows: u64,
    nodes: u64,
    block: usize,
    directed: bool,
    text: bool,
) -> (Vec<u8>, BuildInput) {
    builds::Case {
        rows,
        nodes,
        block,
        directed,
        in_adjacency: true,
        names: if text {
            builds::Names::TEXT
        } else {
            builds::Names::INTEGERS
        },
        shape: builds::InputShape::PLAIN,
        cores: 1,
    }
    .input()
}
