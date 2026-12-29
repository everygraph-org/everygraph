// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The heap that the readers of the edge-map framework hold, against what they reserve:
//! while a body runs, the bytes in use above those before the plan never exceed the
//! budget's use by more than a fixed slack (the plan's small uncounted vectors). Lists
//! that grow one entry at a time, longer than the batch, and a frontier of more lists
//! than a block are the cases where an amortized buffer would hold more than it reserved.
//!
//! A reader that a long list grew gives that batch back within its reservation. A
//! [`View`] runs as a mask over a CSR and over a compressed parent, and materialized; it
//! reads a sparse parent, where few entries are the lists of very many nodes, for a column
//! and for its own lists. The columns of a graph file are read within what its opening counts.
//!
//! Under Miri (CONTRIBUTING.md, "`unsafe`") it runs the framework's `unsafe` code and the
//! counting allocator's on threads.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use everygraph_core::{Budget, Memory, MemorySource, NodeArray, Pages};
use everygraph_engine::weights::PairColumns;
use everygraph_format::adjacency::{Adjacency, Encoded, encode};
use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{Container, Kind, Writer};
use everygraph_io::faults::{self, Faulty};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Node, Raw, Settings, Source, View, all};
use everygraph_memtest::counting::{self, Counting};
use everygraph_memtest::ledger::Ledger;
use everygraph_memtest::probe::alone;

#[global_allocator]
static HEAP: Counting = Counting;

/// Bytes the plan holds outside the budget here: its task list, pool and frontier
/// results, for a graph of a few thousand nodes.
const SLACK: usize = 16 << 10;

/// Entries of the shortest long list. Under Miri, which only checks the `unsafe` code,
/// the lists are shorter than the slack and the test checks nothing else.
const LONG: u32 = if cfg!(miri) { 300 } else { 10_000 };

/// Nodes of the sparse graph, all in one task: far more than the lists of a reader's batch, and
/// under Miri half of them are more.
const SPARSE: u32 = if cfg!(miri) { 2_200 } else { 1 << 18 };

/// Nodes 0, 1 and 2 list `LONG`, `LONG + 1` and `LONG + 2` nodes; the others a few.
fn graph(n: u32) -> (Vec<u64>, Vec<u32>) {
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..n {
        let len = if v < 3 { LONG + v } else { v % 4 };
        targets.extend((0..len).map(|k| (v + 1 + k) % n));
        targets[usize::try_from(offsets[usize::try_from(v).unwrap()]).unwrap()..].sort_unstable();
        offsets.push(targets.len() as u64);
    }
    (offsets, targets)
}

/// A bitset of `len` bits where bit `i` is `keep(i)`.
fn bits(len: u64, keep: impl Fn(u64) -> bool) -> NodeArray<u64> {
    let words = usize::try_from(len.div_ceil(64)).unwrap();
    let mut set = NodeArray::try_from_fn(&Memory::unlimited(), "test", words, |_| 0).unwrap();
    let w = set.as_mut_slice().unwrap();
    for i in (0..len).filter(|&i| keep(i)) {
        w[usize::try_from(i / 64).unwrap()] |= 1 << (i % 64);
    }
    set
}

/// The view of `parent` without nodes 4 mod 5 and entries 1 mod 3: a mask that ranks
/// its nodes and filters each list, with the three long lists kept as nodes 0, 1 and 2.
fn view<S: Source>(parent: &S) -> View<'_, S> {
    let nodes = bits(parent.nodes().into(), |p| p % 5 != 4);
    let entries = bits(parent.entries(), |e| e % 3 != 1);
    let memory = Memory::unlimited();
    View::new(
        parent,
        &memory,
        Settings::default(),
        Some(nodes),
        Some(entries),
    )
    .unwrap()
}

/// The largest excess of the heap over the budget's use, seen from inside the bodies of
/// a scan, a frontier of 256 consecutive nodes (more lists than a block), and random
/// access to the three long lists.
fn excess<S: Source>(source: &S) -> usize {
    let budget = Arc::new(Budget::unlimited());
    let memory = Memory::from(budget.clone());
    let settings = Settings {
        batch_entries: 1,
        ..Settings::default()
    };
    let worst = AtomicUsize::new(0);
    let base = counting::live();
    let seen = || {
        let over = usize::try_from(counting::live() - base).unwrap_or(0);
        let used = usize::try_from(budget.used()).unwrap();
        worst.fetch_max(over.saturating_sub(used), Relaxed);
    };
    EdgeMap::with(source, &memory, settings, |plan| {
        plan.scan((), all, |(): &mut (), (), _, _, _| seen())
            .unwrap();
        let run: Vec<Node<'_>> = (0..256).filter_map(|v| plan.node(v)).collect();
        plan.frontier(&run, |(): &mut (), _, _| seen()).unwrap();
        let long: Vec<Node<'_>> = (0..3).filter_map(|v| plan.node(v)).collect();
        plan.frontier(&[run[10]], |(): &mut (), _, w| {
            for &v in &long {
                w.lists.get(v).unwrap();
                seen();
            }
        })
        .unwrap();
    });
    worst.into_inner()
}

/// The most heap beyond the ledger, at any allocation, of a frontier of the first long
/// list with the usual batch: the reader grows its batch for the list, and gives it back
/// as it goes back to the pool.
fn grown<S: Source>(source: &S) -> u64 {
    beyond(|memory| {
        EdgeMap::with(source, memory, Settings::default(), |plan| {
            let long = plan.node(0).expect("node 0");
            plan.frontier(&[long], |(): &mut (), _, _| ()).unwrap();
        });
    })
}

/// The most heap beyond the ledger, at any allocation, of `run`, which gives back what it
/// reserves.
fn beyond(run: impl FnOnce(&Memory)) -> u64 {
    let ledger = Arc::new(Ledger::new(None, Pages::HEAP, None));
    let memory = Memory::from(Arc::clone(&ledger));
    counting::start();
    run(&memory);
    let most = counting::untracked_by_phase().iter().map(|p| p.1).max();
    assert_eq!(ledger.budget().used(), 0);
    most.unwrap_or(0)
}

/// On a pool whose threads have all started ([`alone`]): a thread that starts during a
/// measurement counts its own state against the readers, up to 139 KB over the slack
/// with 64 threads on 32 cores (exploratory).
#[test]
fn readers_hold_no_more_heap_than_they_reserve() {
    alone(|| {
        let n = 2 * LONG;
        let (offsets, targets) = graph(n);
        let encoded = encode(&offsets, &targets).unwrap();
        let index = encoded.index;
        let compressed = Compressed::new(Adjacency::new(&index, &encoded.data).unwrap());
        let data = Faulty::new(
            MemorySource::new(&encoded.data[..]),
            faults::FaultPlan::NONE,
        );
        let streamed = Compressed::streamed(&index, &data, 0).unwrap();
        let csr = Raw::new(&offsets, &targets).unwrap();
        let (csr_view, compressed_view) = (view(&csr), view(&compressed));
        let mut materialized = view(&csr);
        materialized.materialize(&Memory::unlimited()).unwrap();
        for (name, over, grown) in [
            ("compressed", excess(&compressed), grown(&compressed)),
            ("compressed stream", excess(&streamed), grown(&streamed)),
            ("view of a CSR", excess(&csr_view), grown(&csr_view)),
            (
                "view of compressed",
                excess(&compressed_view),
                grown(&compressed_view),
            ),
            (
                "materialized view",
                excess(&materialized),
                grown(&materialized),
            ),
        ] {
            assert!(
                over <= SLACK,
                "{name}: {over} B of heap above the budget's use"
            );
            assert!(
                grown <= SLACK as u64,
                "{name}: {grown} B of heap beyond the ledger, with a grown batch"
            );
        }
    });
}

/// One node in 64 has 3 entries, so a task of 2^16 entries has more nodes than any batch has
/// lists. [`View::gather`] and [`View::materialize`] give a reader the nodes of a whole task: all
/// of them, nodes apart, short runs, and one long run.
#[test]
fn a_view_of_a_sparse_parent_is_read_within_what_its_readers_reserve() {
    alone(|| {
        let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
        for v in 0..SPARSE {
            if v % 64 == 1 {
                targets.extend([v - 1, v, v + 1]);
            }
            offsets.push(targets.len() as u64);
        }
        let Encoded { index, data } = encode(&offsets, &targets).unwrap();
        let bytes = Faulty::new(MemorySource::new(&data[..]), faults::FaultPlan::NONE);
        let compressed = Compressed::new(Adjacency::new(&index, &data).unwrap());
        let streamed = Compressed::streamed(&index, &bytes, 0).unwrap();
        // Under Miri a view that scans its parent, and in memory one that picks lists: those of a
        // stream take it minutes, and `readers_hold_no_more_heap_than_they_reserve` reads some.
        for (parent, source, under_miri) in
            [("in memory", &compressed, 2), ("streamed", &streamed, 1)]
        {
            type Keep = fn(u64) -> bool;
            let kept: [(&str, Option<Keep>); 4] = [
                ("all nodes", None),
                ("nodes apart", Some(|v| v % 2 == 0)),
                ("runs of two", Some(|v| v % 3 != 0)),
                ("one run", Some(|v| v < u64::from(SPARSE / 2))),
            ];
            let views = if cfg!(miri) { under_miri } else { kept.len() };
            for (nodes, keep) in kept.into_iter().take(views) {
                let keep = keep.map(|keep| bits(SPARSE.into(), keep));
                let (free, settings) = (Memory::unlimited(), Settings::default());
                let mut view = View::new(source, &free, settings, keep, None).unwrap();
                let gathered = beyond(|memory| {
                    drop(view.gather(memory, "test", |e| e).unwrap());
                });
                let copied = beyond(|memory| {
                    view.materialize(memory).unwrap();
                    view.release();
                });
                assert!(
                    gathered.max(copied) <= SLACK as u64,
                    "{parent}, {nodes}: gather {gathered} B, materialize {copied} B of heap \
                     beyond the ledger"
                );
            }
        }
    });
}

/// The layouts of a column of the pairs, alone and beside one of the events, of so many batches
/// that each is far larger than the slack: while they are read, and once they are, the heap is
/// what [`PairColumns::opening`] counts, no more.
///
/// It fails when the opening leaves out the bytes that a layout is parsed from, the layout of the
/// events, or what the columns keep.
#[test]
#[cfg_attr(miri, ignore = "no unsafe code of its own")]
fn the_columns_of_a_graph_are_read_within_what_their_opening_counts() {
    let scopes = [
        ("adjacency.out.pair", 1 << 13),
        ("adjacency.out.event", 1 << 14),
    ];
    alone(|| {
        for scopes in [&scopes[..1], &scopes] {
            let mut writer = Writer::create(MemorySource::new(Vec::new())).unwrap();
            for &(scope, rows) in scopes {
                let spec = ColumnSpec {
                    batch_rows: 1,
                    ..ColumnSpec::new("amount", ColumnType::Float64, rows)
                };
                let ones: Vec<f64> = (0..rows).map(|_| 1.0).collect();
                write_column(&mut writer, scope, &spec, &*ones, None).unwrap();
            }
            // Its record says how the graph was read: here it has none.
            let kind = Kind::ADJACENCY_INDEX;
            (writer.add_section("adjacency.out.index", kind, b"", None)).unwrap();
            writer.commit().unwrap();
            let file = Container::open(writer.into_sink()).unwrap();
            let over = beyond(|memory| {
                let columns = PairColumns::of(&file, memory).unwrap();
                // The heap is compared with the ledger at the next allocation.
                drop(std::hint::black_box(Box::new([0_u8; 64])));
                drop(columns);
            });
            assert!(
                over <= SLACK as u64,
                "{over} B beyond the ledger: {scopes:?}"
            );
        }
    });
}
