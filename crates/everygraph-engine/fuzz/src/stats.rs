// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The planner on a graph file whose `.stats` sections lie (`docs/ux-contract.md` P-22):
//! a reader takes the counts of a plan from the statistics, and a file can hold
//! statistics that pass every check of their record and are not those of its lists.
//! Such a file must never kill the process: every call of the registry, planned from the
//! lie and run in the budget its plan names, ends with its result, or with a refusal or
//! the memory error of a reservation, and the process's ledger holds what it held before.
//! A result is the result of the same call on the file with its true statistics. With
//! true statistics no call fails. The harness bounds the heap, so a buffer sized by a
//! lie fails the target too.
//!
//! The input: the nodes; flags (directed, the file holds its in-adjacency, the
//! statistics lie, the budget is the smallest named or twice it, the graph has a hub,
//! the lie is flat); 12 bytes of the size the lie gives the in-lists; 16 bytes of the
//! degrees of the lie, the profile of another graph of the same nodes and entries; then
//! the pairs of the graph, two bytes each.
//!
//! A hub is a node with more neighbours than a reader's batch holds
//! (`Settings::batch_entries`), and a flat lie gives every node the same degree: the
//! plan then counts no reader's buffer for the long list, and the kernel's own
//! reservation for it is refused (`edge_map`'s conversions of a refused reservation).
//! Without a hub the longest list of 48 nodes changes no holder of a plan. A graph with
//! a hub runs one call of the registry, which the next to last byte of the lie's degrees
//! chooses by rendezvous hashing over the calls' names and parameters: a call added to
//! the registry takes over only the inputs it wins, so the corpus keeps reaching what it
//! reached, with at most two iterations ([`HUB_ITERATIONS`]). The last byte gives the
//! hub's size.

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{
    Budget, Memory, MemoryAccountant, MemoryError, MemoryKind, MemorySource, Pages, Rounding,
};
use everygraph_engine::planner::{self, Machine, Origin, Request};
use everygraph_engine::run::{self, Call, Column, FileAdjacency, RunError, Session, Table};
use everygraph_format::adjacency::{
    AdjacencyIndex, AdjacencyStats, DegreeProfile, InLists, InListsCounter, ListCounts, encode,
};
use everygraph_format::container::{Container, Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_fuzz_harness::{Linear, Outcome, Target};
use everygraph_kernels::edge_map::Error;
use everygraph_kernels::operation::{Type, Value};

pub const TARGET: Target = Target {
    name: "stats",
    run,
    // Work: the calls planned, twice every call of the registry at most. Heap: a graph
    // of at most 48 nodes, or of a hub and its 73,472 neighbours at most, its file
    // twice, and the state of one call at a time.
    work: Linear {
        per_byte: 0,
        fixed: 512,
    },
    heap: Linear {
        per_byte: 4096,
        fixed: 32 << 20,
    },
    file: None,
};

type Mem = MemorySource<Vec<u8>>;

/// The sections of one adjacency.
const OUT: [&str; 3] = [
    "adjacency.out.index",
    "adjacency.out.data",
    "adjacency.out.stats",
];
const IN: [&str; 3] = [
    "adjacency.in.index",
    "adjacency.in.data",
    "adjacency.in.stats",
];

/// The neighbours of a hub: from the entries of a reader's batch
/// (`Settings::batch_entries`), in steps that the last byte of the lie's degrees counts,
/// up to a list whose buffer is well above the room that the upper bounds of a plan
/// leave. In between are the sizes at which the buffer still fits and takes the room of
/// a later holder.
const HUB: u32 = 8192;
const HUB_STEP: u32 = 256;

/// A budget for a call whose plan has no bound.
const UNBOUNDED: u64 = 64 << 20;

/// The limit of the process's ledger: above every budget a plan of a small graph names.
const LEDGER: u64 = 1 << 40;

/// What an input says.
struct Case<'a> {
    lists: Vec<Vec<u32>>,
    directed: bool,
    in_file: bool,
    lies: bool,
    twice: bool,
    /// The graph has a hub: one call runs on it, the one the input names.
    hub: bool,
    /// The lie gives every node the same degree, as near as the entries allow.
    flat: bool,
    in_lists: &'a [u8],
    degrees: &'a [u8],
}

impl<'a> Case<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let (&[nodes, flags], rest) = bytes.split_first_chunk::<2>()?;
        let (in_lists, rest) = rest.split_at_checked(12)?;
        let (degrees, pairs) = rest.split_at_checked(16)?;
        let hub = if flags & 16 == 0 {
            0
        } else {
            HUB + HUB_STEP * u32::from(degrees[15])
        };
        let n = 2 + u32::from(nodes % 47) + hub;
        let directed = flags & 1 != 0;
        let mut lists = vec![Vec::new(); n as usize];
        // The neighbours of the hub, node 0, are the nodes past those of the pairs.
        for v in n - hub..n {
            lists[0].push(v);
            if !directed {
                lists[v as usize].push(0);
            }
        }
        for p in pairs.as_chunks::<2>().0 {
            let (u, v) = (u32::from(p[0]) % n, u32::from(p[1]) % n);
            lists[u as usize].push(v);
            if !directed {
                lists[v as usize].push(u);
            }
        }
        for list in &mut lists {
            list.sort_unstable();
            list.dedup();
        }
        Some(Self {
            lists,
            directed,
            in_file: directed && flags & 2 != 0,
            lies: flags & 4 != 0,
            twice: flags & 8 != 0,
            hub: hub > 0,
            flat: flags & 32 != 0,
            in_lists,
            degrees,
        })
    }

    /// The lists turned around.
    fn transposed(&self) -> Vec<Vec<u32>> {
        let mut back = vec![Vec::new(); self.lists.len()];
        for (u, list) in (0..).zip(&self.lists) {
            for &v in list {
                back[v as usize].push(u);
            }
        }
        back
    }

    /// The graph file: each adjacency with its statistics, true or as the input lies.
    fn file(&self, lies: bool) -> Vec<u8> {
        let mut w = Writer::create(MemorySource::new(Vec::new())).expect("a writer in memory");
        adjacency(&mut w, OUT, &self.lists, lies.then_some(self));
        if self.in_file {
            adjacency(&mut w, IN, &self.transposed(), lies.then_some(self));
        }
        let mut record = Provenance::default();
        let directed = if self.directed { "true" } else { "false" };
        record.parameters.insert("directed".into(), directed.into());
        identity::seal(
            &mut w,
            "provenance/ingest",
            record,
            true,
            &Memory::unlimited(),
        )
        .expect("the graph just written");
        w.commit().expect("a commit in memory");
        w.into_sink().into_inner()
    }

    /// The statistics of another graph of `nodes` nodes and `entries` entries, whose
    /// degrees the input gives, with the size the input gives its in-lists.
    fn lie(&self, nodes: u32, entries: u64, counts: ListCounts) -> AdjacencyStats {
        let n = u64::from(nodes);
        let mut degrees = vec![0_u64; nodes as usize];
        let mut left = entries;
        if self.flat {
            for (v, d) in (0..).zip(&mut degrees) {
                *d = entries / n + u64::from(v < entries % n);
            }
            left = 0;
        }
        for &b in self.degrees {
            let d = &mut degrees[usize::from(b) % nodes as usize];
            let more = (1 + u64::from(b >> 5)).min(n - *d).min(left);
            *d += more;
            left -= more;
        }
        for d in &mut degrees {
            let more = (n - *d).min(left);
            *d += more;
            left -= more;
        }
        let lists: Vec<Vec<u32>> = degrees.iter().map(|&d| (0..d as u32).collect()).collect();
        let (index, _) = encoded(&lists);
        let word = |at: usize| {
            let bytes = self.in_lists[at..at + 4].try_into().expect("4 bytes");
            u32::from_le_bytes(bytes)
        };
        // A size the record's checks allow for these nodes and entries, or any size at
        // all, which they refuse.
        let within = |x: u32, low: u64, high: u64| low + u64::from(x) % (high - low + 1);
        let control = entries.div_ceil(4);
        let lists = n.min(entries);
        let in_lists = if word(8) & 1 == 0 {
            InLists {
                data_bytes: within(
                    word(0),
                    entries + control,
                    4 * entries + (entries + 3 * lists) / 4,
                ),
                max_degree: within(word(4), entries.div_ceil(n), lists) as u32,
            }
        } else {
            InLists {
                data_bytes: u64::from(word(0)) << (word(8) >> 1 & 31),
                max_degree: word(4),
            }
        };
        AdjacencyStats::new(DegreeProfile::of(&index), counts).with_in_lists(in_lists)
    }
}

/// The index of `lists`, and their index and data parts as a file holds them.
fn encoded(lists: &[Vec<u32>]) -> (AdjacencyIndex, [Vec<u8>; 2]) {
    let mut offsets = vec![0_u64];
    for list in lists {
        offsets.push(offsets.last().expect("one offset") + list.len() as u64);
    }
    let e = encode(&offsets, &lists.concat()).expect("sorted lists of nodes");
    let index = AdjacencyIndex::parse(&e.index).expect("the index just encoded");
    (index, [e.index, e.data])
}

/// Adds the adjacency `lists` under `names`, with its statistics, or with those `lie`
/// gives it.
fn adjacency(w: &mut Writer<Mem>, names: [&str; 3], lists: &[Vec<u32>], lie: Option<&Case<'_>>) {
    let (index, [index_bytes, data]) = encoded(lists);
    let nodes = index.nodes();
    let mut counts = ListCounts::default();
    let mut in_lists = InListsCounter::new(&Memory::unlimited(), nodes).expect("memory");
    for (v, list) in (0..).zip(lists) {
        counts.add_list(v, list.iter().copied());
        for &t in list {
            in_lists.add(v, t);
        }
    }
    let add = |w: &mut Writer<Mem>, name, kind, bytes: &[u8]| {
        w.add_section(name, kind, bytes, None)
            .expect("a section in memory");
    };
    add(w, names[0], Kind::ADJACENCY_INDEX, &index_bytes);
    add(w, names[1], Kind::ADJACENCY_DATA, &data);
    let stats = match lie {
        Some(case) => case.lie(nodes, index.entries(), counts),
        None => {
            AdjacencyStats::new(DegreeProfile::of(&index), counts).with_in_lists(in_lists.finish())
        }
    };
    let stats = stats.to_bytes(&binding(|name| w.get(name).map(|e| e.hash), names));
    add(w, names[2], Kind::ADJACENCY_STATS, &stats);
}

/// What binds the statistics of the adjacency `names` to its sections, by their hashes.
fn binding(hash: impl Fn(&str) -> Option<[u8; 32]>, names: [&str; 3]) -> [u8; 32] {
    let of = |name| hash(name).expect("a section just written");
    AdjacencyStats::binding(&of(names[0]), &of(names[1]))
}

/// One adjacency of an open file: its index, its data part, and its statistics as the
/// file states them; `None` for statistics that their record's checks refuse.
struct Side {
    index: AdjacencyIndex,
    data: Mem,
    stats: Option<AdjacencyStats>,
}

impl Side {
    fn open(file: &Container<Mem>, names: [&str; 3]) -> Self {
        let bytes = |name: &str| {
            let section = file.section(name).expect("a section of the file");
            everygraph_core::ByteSource::as_slice(&section)
                .expect("a section in memory")
                .to_vec()
        };
        let index = AdjacencyIndex::parse(&bytes(names[0])).expect("the index written");
        let sections = binding(|name| file.get(name).map(|e| e.hash), names);
        let stats = AdjacencyStats::parse(&bytes(names[2]), &index, &sections);
        Self {
            data: MemorySource::new(bytes(names[1])),
            stats: stats.ok().flatten(),
            index,
        }
    }
}

/// How a call ended: its result as bits, or nothing for a refusal or a memory error.
type Ended = Option<Vec<u64>>;

/// Every call of the registry on the graph of `file`, planned from the statistics the
/// file states and run in the budget the plan names. `truthful` says the statistics are
/// those of the lists: no call may then fail.
fn calls(file: Vec<u8>, case: &Case<'_>, truthful: bool, seen: &mut Outcome) -> Vec<Ended> {
    let bytes = file.len() as u64;
    let file = Container::open(MemorySource::new(file)).expect("the file just written");
    let out = Side::open(&file, OUT);
    let inn = case.in_file.then(|| Side::open(&file, IN));
    // A reader counts the degrees itself when a record does not pass its checks.
    let (Some(stats), Some(in_stats)) = (
        out.stats.as_ref(),
        inn.as_ref()
            .map(|i| i.stats.as_ref())
            .unwrap_or(out.stats.as_ref()),
    ) else {
        assert!(!truthful, "true statistics did not pass their checks");
        return Vec::new();
    };
    let mut graph = planner::GraphFacts {
        directed: case.directed,
        in_memory: true,
        in_size: stats.in_lists().map(|i| planner::InLists {
            data_bytes: i.data_bytes,
            max_degree: i.max_degree,
        }),
        ..planner::GraphFacts::of(
            &out.index,
            stats.degrees(),
            None,
            bytes,
            out.index.entries(),
        )
    };
    if let Some(inn) = &inn {
        graph = graph.with_in(&inn.index, in_stats.degrees());
    }
    let lists = FileAdjacency {
        file: &file,
        index: &out.index,
        data: &out.data,
        stream: None,
        inn: inn.as_ref().map(|i| {
            (
                &i.index,
                &i.data as &(dyn everygraph_core::ByteSource + Sync),
            )
        }),
        events: [None, None],
        pairs: None,
        directed: case.directed,
    };
    let machine = Machine {
        cores: NonZeroUsize::MIN,
        hardware_threads: NonZeroUsize::MIN,
        memory: None,
        storage: None,
        pages: Rounding::NONE,
    };
    let root = planner::process_ledger(LEDGER, Pages::HEAP).expect("a ledger of 1 TiB");
    root.try_reserve("a graph", MemoryKind::Anonymous, graph.held.min(LEDGER / 2))
        .expect("room for the indexes");
    let baseline = root.used();
    let ask = |budget: u64| Request {
        memory: Some((budget, Origin::Argument)),
        ..Request::default()
    };
    let mut ended = Vec::new();
    let ops: Vec<Call> = everygraph_engine::operations()
        .into_iter()
        .flat_map(|e| e.variants(out.index.nodes() / 2))
        .collect();
    // A graph with a hub is some tens of thousands of nodes: it runs one call, which the
    // input chooses, so that an input stays a few milliseconds of work.
    let only = case.hub.then(|| chosen(&ops, case.degrees[14]));
    for (_, op) in (0..).zip(ops).filter(|&(i, _)| only.is_none_or(|k| k == i)) {
        let op = if case.hub { short(op) } else { op };
        seen.work(1);
        let refused = planner::plan(&op, &graph, &machine, &ask(1)).expect("no machine figure");
        let Some(refusal) = refused.refusal() else {
            panic!("{}: a plan that fits one byte", op.name());
        };
        if refusal.error == "Unsupported" {
            continue;
        }
        let named = refusal
            .shortfall
            .as_ref()
            .and_then(|s| s.smallest_budget_bytes);
        let budget = named.map_or(
            UNBOUNDED,
            |s| if case.twice { s.saturating_mul(2) } else { s },
        );
        let end = call(&op, (&graph, &lists, &machine), ask(budget), &root);
        assert_eq!(
            root.used(),
            baseline,
            "{}: the ledger after the call",
            op.name()
        );
        match &end {
            Ok(_) => {}
            Err(RunError::Refused(_) | RunError::Kernel(Error::Memory(MemoryError::Budget(_))))
                if !truthful || budget > LEDGER / 2 => {}
            Err(e) => panic!("{}: {e:?}", op.name()),
        }
        ended.push(end.ok().filter(|_| op.deterministic()));
    }
    ended
}

/// The call of `ops` that `byte` chooses: the one whose name and parameters, with
/// `byte`, hash highest (rendezvous hashing, FNV-1a). A node a call is given is not part
/// of its key: it depends on the graph.
fn chosen(ops: &[Call], byte: u8) -> usize {
    let score = |op: &Call| {
        let nodes: Vec<&str> = op
            .entry()
            .params
            .iter()
            .filter(|p| p.ty == Type::Node)
            .map(|p| p.name)
            .collect();
        let mut key = format!("{byte} {}", op.name());
        for (name, value) in op.parameters() {
            if !nodes.contains(&name) {
                key.push_str(&format!(" {name}={value}"));
            }
        }
        key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    (0..ops.len()).max_by_key(|&i| score(&ops[i])).unwrap_or(0)
}

/// Iterations of a call on a graph with a hub, at most: the reservation of the hub's
/// list comes before the first. A hundred iterations of `pagerank` over 73,472
/// neighbours in a build with libFuzzer's instrumentation pass its 10 s per input (the
/// timeout find `a0a3d321…`, 9.2 s of CPU on an idle core, in the corpus).
const HUB_ITERATIONS: u32 = 2;

/// `op`, its iterations at most [`HUB_ITERATIONS`] where it has a `max_iter`.
fn short(op: Call) -> Call {
    let iterates = op.entry().params.iter().any(|p| p.name == "max_iter");
    if !iterates {
        return op;
    }
    op.with("max_iter", Value::Count(HUB_ITERATIONS))
        .expect("a count of iterations")
}

/// Plans `op` as `request` asks, admits it into `root` and runs it: its result as bits.
fn call(
    op: &Call,
    (graph, lists, machine): (&planner::GraphFacts, &FileAdjacency<'_, Mem>, &Machine),
    request: Request,
    root: &Arc<Budget>,
) -> Result<Vec<u64>, RunError> {
    let mut session = Session::new();
    let request = request.within(root, graph.held);
    let plan = planner::plan(op, graph, machine, &request).expect("no machine figure");
    let refused = |plan: &planner::Plan| {
        let refusal = plan.refusal().expect("a plan that was not admitted");
        RunError::Refused(Box::new(refusal.clone()))
    };
    let grant = plan.admit(root, &mut session).map_err(|p| refused(&p))?;
    let table = run::execute(
        grant.plan(),
        lists,
        &grant.memory(),
        &mut session,
        &|_| {},
        None,
    )?;
    Ok(bits(&table))
}

/// Every value of every column, as bits.
fn bits(table: &Table) -> Vec<u64> {
    let mut out = Vec::new();
    for (_, column, _) in table.columns() {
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

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some(case) = Case::parse(bytes) else {
        return;
    };
    let truth = calls(case.file(false), &case, true, seen);
    seen.see(&truth);
    if !case.lies {
        return;
    }
    let lied = calls(case.file(true), &case, false, seen);
    // A lie that its record's checks refuse plans nothing.
    for (told, lied) in truth.iter().zip(&lied) {
        if let (Some(told), Some(lied)) = (told, lied) {
            assert_eq!(told, lied, "a lie changed a result");
        }
    }
    let ran: Vec<bool> = lied.iter().map(Option::is_some).collect();
    seen.see(&ran);
}
