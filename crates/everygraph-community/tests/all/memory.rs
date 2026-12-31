// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The memory of Leiden and of the map tree against the thread count.

#![allow(clippy::disallowed_methods, reason = "test code on small graphs")]

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use everygraph_community::hierarchy::{self, Hierarchy, PairWeight};
use everygraph_community::map::{self, MapOptions};
use everygraph_community::{
    Communities, EdgeWeights, Mode, Options, leiden, leiden_weighted, operations,
};
use everygraph_core::{Budget, InsufficientBudget, Memory, MemorySource, NodeArray, par};
use everygraph_fixtures::file;
use everygraph_format::container::{Container, Provenance};
use everygraph_kernels::edge_map::{EdgeMap, Error, Settings};
use everygraph_kernels::operation::{Checkpoint, Counts, Holder, Holds, KernelInput, Times, Value};

use crate::support::{Pairs, Plain, sparse_planted};

/// Three hubs, each joined to one node of each of 36,000 triangles: rows with more keys
/// than a worker's table holds, in local moving, in refinement and in the quotient graph.
fn hubs() -> Pairs {
    const TRIANGLES: u32 = 36_000;
    let corner = |t: u32, i: u32| 3 + 3 * t + i % 3;
    let sides = (0..TRIANGLES).flat_map(|t| (0..3).map(move |i| (t, i)));
    let sides = sides.map(|(t, i)| (corner(t, i), corner(t, i + 1)));
    let spokes = (0..3).flat_map(|h| (0..TRIANGLES).map(move |t| (h, corner(t, h))));
    (3 + 3 * TRIANGLES, sides.chain(spokes).collect())
}

/// A clique of 700 nodes in a sparse graph: a community whose lists are cut into pieces.
fn clique() -> Pairs {
    let (n, mut pairs) = sparse_planted(40, 200, 6, 2, 3);
    pairs.extend((0..700).flat_map(|u| (u + 1..700).map(move |v| (u, v))));
    (n, pairs)
}

/// 1,024 nodes in pairs, then a clique of 362: a run of 2^10 entries is one block, and the pairs
/// are the first. So one sub-round of refinement has four nodes of five, and for the nodes of a
/// sub-round it holds the most. (With the entries of a table too wide, 2^18, the plan has room
/// for more, which would hide what is missing.)
fn one_round() -> Pairs {
    let pairs = (0..512).map(|i| (2 * i, 2 * i + 1));
    let clique = (1024..1386).flat_map(|u| (u + 1..1386).map(move |v| (u, v)));
    (1386, pairs.chain(clique).collect())
}

/// Five cliques of 54 nodes and 251 triangles: fewer than 1,024 nodes and 2^14 entries, but
/// more than that with the nodes, so the quotient graph is built in two tasks.
fn two_tasks() -> Pairs {
    let sizes = [54; 5].into_iter().chain([3; 251]);
    let blocks = sizes.scan(0, |at, size| {
        *at += size;
        Some(*at - size..*at)
    });
    let pairs = blocks.flat_map(|b| {
        b.clone()
            .flat_map(move |u| (u + 1..b.end).map(move |v| (u, v)))
    });
    (1023, pairs.collect())
}

fn on<R: Send>(threads: usize, f: impl FnOnce() -> R + Send) -> R {
    par::with_threads(NonZeroUsize::new(threads).unwrap(), f).unwrap()
}

/// Leiden's result to the bit.
fn bits(c: &Communities) -> (Vec<u32>, Vec<Vec<u32>>, u64) {
    let whole = |a: &everygraph_core::NodeArray<u32>| a.iter().copied().collect();
    let level = |l| whole(&c.levels.map(l, &Memory::unlimited()).unwrap());
    let levels = (0..c.levels.len()).map(level).collect();
    (whole(&c.membership), levels, c.modularity.to_bits())
}

/// What one thread reserved is enough for more: the same bits, and nothing refused. The
/// tables of up to 16 threads are in the peak of one, and no other buffer of Leiden or of
/// the map tree is one a thread on lists held in memory.
#[test]
fn more_threads_need_no_more_memory_than_one() {
    let planted = sparse_planted(256, 256, 8, 2, 7);
    let graphs = [
        ("hubs", hubs()),
        ("clique", clique()),
        ("planted", planted),
        ("two tasks", two_tasks()),
    ];
    for (name, (n, pairs)) in graphs {
        let lists = Plain::from_pairs(n, &pairs);
        let csr = lists.csr();
        for mode in [Mode::Deterministic, Mode::Fast] {
            let options = Options {
                mode,
                ..Options::default()
            };
            let run = |threads, budget: &Arc<Budget>| {
                let memory = Memory::from(Arc::clone(budget));
                on(threads, || {
                    leiden(&csr, &memory, Settings::default(), &options)
                })
            };
            let free = Arc::new(Budget::unlimited());
            let one = run(1, &free).unwrap();
            for threads in [8, 16] {
                let what = format!("{name}, {mode:?}, {threads} threads");
                let budget = Arc::new(Budget::new(free.peak()));
                let c = run(threads, &budget).unwrap_or_else(|e| panic!("{what}: {e}"));
                if mode == Mode::Deterministic {
                    assert!(bits(&c) == bits(&one), "{what}");
                }
            }
            if mode == Mode::Fast {
                continue;
            }
            let communities = one.membership.as_slice().unwrap();
            let o = MapOptions::default();
            let tree = |threads, budget: &Arc<Budget>| {
                let memory = Memory::from(Arc::clone(budget));
                let settings = Settings::default();
                on(threads, || {
                    map::build(&csr, &memory, settings, communities, &o).map(|t| {
                        let whole = |a: &[u32]| a.to_vec();
                        (
                            whole(t.parent.as_slice().unwrap()),
                            whole(t.leaf.as_slice().unwrap()),
                        )
                    })
                })
            };
            let free = Arc::new(Budget::unlimited());
            let one = tree(1, &free).unwrap();
            for threads in [8, 16] {
                let budget = Arc::new(Budget::new(free.peak()));
                let found = tree(threads, &budget);
                assert!(found.unwrap() == one, "{name}, the map, {threads} threads");
            }
        }
    }
}

/// The most that a budget held for `purpose`.
fn peak_of(budget: &Budget, purpose: &str) -> u64 {
    let purposes = budget.report().purposes;
    let of = purposes.iter().filter(|p| p.purpose == purpose);
    of.map(|p| p.peak).sum()
}

const QUOTIENTS: &str = "quotient graphs";

/// The checkpoint of a run in a budget that has room for this many bytes of quotient graphs.
#[derive(Debug)]
struct Watched {
    budget: Arc<Budget>,
    room: u64,
    /// The bytes of the quotient graphs that the run said at each count, and the most that it
    /// had held of them until then.
    said: Mutex<Vec<(Holds, u64)>>,
}

impl Checkpoint for Watched {
    fn reached(&self, counted: &[(&'static str, Holds)]) -> Result<bool, InsufficientBudget> {
        let [(QUOTIENTS, holds)] = *counted else {
            panic!("{counted:?}")
        };
        let before = peak_of(&self.budget, QUOTIENTS);
        self.said.lock().unwrap().push((holds, before));
        if holds.least > self.room {
            return Err(InsufficientBudget::new(QUOTIENTS, holds.least, self.room));
        }
        Ok(holds.most > self.room)
    }
}

/// A run of every variant of the entry holds what its plan says and no more: each exact
/// holder to the byte, and as quotient graphs at most what it counted at its checkpoints. A
/// budget that holds the most of its first count is not asked again. In one of just what it
/// counted last it comes to its end too: until its first checkpoint it holds only the exact
/// holders, and until each later one no more than the least of the count before (P-22). One
/// byte less is refused at the last count, not before. And what each count calls enough ends
/// the run, so a person who was refused at any of them needs one more try. On rows too wide for a table; on a
/// community whose lists are cut into pieces; on a planted graph; on a dense graph
/// without communities, whose second quotient graph has most of the entries of the first; and
/// on a path, whose iterations have the most levels: what they hold does not grow with them; and at
/// a resolution of 30 on a planted graph, whose first quotient graph has fewer nodes and a second
/// that takes all the room.
/// Kills a second count that leaves out the first graph, a bound of an iteration that is
/// not of the graph's while another follows, a run that takes the most at once, a level state
/// without the communities of the iteration before, and a count that has these for the nodes of
/// the first quotient graph alone.
#[test]
fn a_run_holds_what_its_entry_declares() {
    /// For the edge map's buffers, which are the planner's to count.
    const BUFFERS: u64 = 1 << 18;
    let [entry] = operations()[..] else {
        unreachable!("one operation")
    };
    let graphs = [
        ("hubs", hubs()),
        ("clique", clique()),
        ("planted", sparse_planted(64, 128, 8, 2, 7)),
        ("one round", one_round()),
        ("dense", sparse_planted(1, 1500, 100, 0, 4)),
        ("resolution 30", sparse_planted(500, 100, 30, 30, 4)),
        ("path", (30_000, (1..30_000).map(|v| (v - 1, v)).collect())),
    ];
    // Ten iterations hold what three do.
    let calls =
        entry
            .variants(0)
            .into_iter()
            .filter_map(|call| match call.args().value("quality") {
                Some(Value::Choice("low")) => Some((1_usize, call)),
                Some(Value::Choice("normal")) => Some((3, call)),
                _ => None,
            });
    let calls: Vec<_> = calls.collect();
    let (mut late, mut early, mut third) = (0, 0, 0);
    for (name, (n, pairs)) in graphs {
        let lists = Plain::from_pairs(n, &pairs);
        let csr = lists.csr();
        let entries = lists.targets.len();
        let free = Memory::unlimited();
        let weights = NodeArray::try_from_fn(&free, "test", entries, |_| 1.5).unwrap();
        for (iterations, call) in &calls {
            let mut call = call.clone();
            if name == "resolution 30" {
                // These calls show it, and the graph has the most entries.
                if call.deterministic() || call.weight().is_none() || *iterations == 1 {
                    continue;
                }
                call = call.with("resolution", Value::Real(30.0)).unwrap();
            }
            let what = format!("{name}, {:?}", call.parameters());
            let weighted = call.weight().is_some();
            // The fast mode gives one result again on one thread only.
            let threads = if call.deterministic() { 4 } else { 1 };
            let run = |limit, room| {
                let budget = Arc::new(Budget::new(limit));
                let memory = Memory::from(Arc::clone(&budget));
                let checkpoint = Watched {
                    budget: Arc::clone(&budget),
                    room,
                    said: Mutex::default(),
                };
                let run = || {
                    EdgeMap::with(&csr, &free, Settings::default(), |plan| {
                        let lanes = KernelInput {
                            checkpoint: &checkpoint,
                            ..KernelInput::out(&plan, false)
                                .weighted([weighted.then_some(&weights), None])
                        };
                        call.run(&lanes, &memory).map(drop)
                    })
                };
                let ran = on(threads, run);
                (ran, budget, checkpoint.said.into_inner().unwrap())
            };
            let (ran, budget, said) = run(u64::MAX, u64::MAX);
            ran.unwrap_or_else(|e| panic!("{what}: {e}"));
            let [(first, before)] = said[..] else {
                panic!("{what}: {said:?}, in a budget that holds the most")
            };
            let counts = Counts {
                nodes: n,
                entries: entries as u64,
                max_degree: 0,
                directed: false,
                in_lists: false,
                weighted,
                repeats: false,
                workers: threads as u64,
            };
            let (work, mut exact, mut most) = (call.work(&counts), 0, 0);
            // The weights are the caller's.
            for h in work.holders().filter(|h| h.name != "pair weights") {
                if h.name == QUOTIENTS {
                    most = h.most(&counts).unwrap();
                    let held = peak_of(&budget, QUOTIENTS);
                    // Where nothing binds, the rows of the first are kept while they are
                    // counted, in the bound of the plan.
                    assert!(held <= first.most.max(before), "{what}: {held}");
                    assert!(before <= most && first.most <= most, "{what}: {before}");
                } else {
                    let held: u64 = h.purposes.iter().map(|p| peak_of(&budget, p)).sum();
                    assert_eq!(held, h.least(&counts), "{what}: {}", h.name);
                    exact += held;
                }
            }
            assert_eq!(*iterations > 1, first.most == most, "{what}");
            // All that it counts, in the budget of each count but the last.
            let mut said = vec![(first, 0)];
            let needs = loop {
                let room = said.last().unwrap().0.least;
                let (ran, _, now) = run(exact + room + BUFFERS, room);
                let same = |(a, b): (&(Holds, u64), &(Holds, u64))| a.0 == b.0;
                assert!(said.iter().zip(&now).all(same), "{what}: {said:?}, {now:?}");
                assert!(now.len() >= said.len(), "{what}: {now:?}");
                for two in now.windows(2) {
                    let [(was, _), (is, held)] = two else {
                        unreachable!()
                    };
                    assert!(*held <= was.least, "{what}: {now:?}");
                    assert!(
                        was.least <= is.least && is.most <= was.most,
                        "{what}: {now:?}"
                    );
                }
                said = now;
                match ran {
                    Ok(()) => break room,
                    // It names more than it had, or the next try would be the same.
                    Err(Error::Memory(e)) => {
                        let least = said.last().unwrap().0.least;
                        assert!(least > room, "{what}, with room for {room} bytes: {e}");
                    }
                    Err(e) => panic!("{what}, with room for {room} bytes: {e}"),
                }
            };
            assert_eq!(said[0].1, 0, "{what}: {said:?}");
            // What any count calls enough, one of a later iteration too, ends the whole run.
            let mut enough: Vec<u64> = said.iter().map(|(holds, _)| holds.most).collect();
            enough.dedup();
            for room in enough {
                let (ran, ..) = run(exact + room + BUFFERS, room);
                assert!(ran.is_ok(), "{what}: {room} is not enough: {said:?}");
            }
            third += u32::from(matches!(&said[..], [_, b, c, ..] if c.0.least > b.0.least));
            assert!(said.len() <= 2 * *iterations, "{what}: {said:?}");
            if needs > 0 {
                let (ran, _, below) = run(exact + needs + BUFFERS, needs - 1);
                assert!(
                    ran.is_err(),
                    "{what}, with room for less than {needs} bytes"
                );
                assert_eq!(below.last().unwrap().0.least, needs, "{what}");
            }
            late += u32::from(needs > first.least);
            early += u32::from(needs < first.most);
        }
    }
    // The second count says more than the first is sure of, and less than its bound; and the
    // third, of the next iteration, more than both.
    assert!(late > 0 && early > 0 && third > 0, "{late} {early} {third}");
}

/// A run that keeps its communities ([`hierarchy::keep`]) stores what the run of the entry finds,
/// with all its levels, in the memory that [`hierarchy::KEPT`] declares: a budget with room for what
/// it counted last holds the run and the writing of its result too, and one byte less is refused at
/// a count. On graphs with many nodes and few levels, and one with no edge; and with weights, whose
/// lists in the file are largest beside a dense quotient graph, where they use every bit of theirs.
/// Kills a plan without the levels, one without the lists of weights, and one that counts these once.
#[test]
fn a_run_that_keeps_its_levels_holds_what_it_declares() {
    const BUFFERS: u64 = 1 << 18;
    /// What a pair weighs, by its smaller and its larger node.
    type OfPair = fn(u32, u32) -> f64;
    let path = |n: u32| (1..n).map(|v| (v - 1, v)).collect::<Vec<_>>();
    let graphs = [
        ("planted", sparse_planted(64, 128, 8, 2, 7)),
        ("dense", sparse_planted(1, 2_000, 300, 0, 4)),
        ("path", (30_000, path(30_000))),
        ("alone", (200_000, path(5_000))),
        ("no edge", (5_000, Vec::new())),
    ];
    let weighted: [(&str, Option<OfPair>); 4] = [
        ("no weight", None),
        ("even weights", Some(|_, _| 1.5)),
        (
            "uneven weights",
            Some(|u, _| if u == 0 { 1e18 } else { 1.5 }),
        ),
        (
            "fine weights",
            Some(|u, v| 1.0 + f64::from((u * 7919 + v * 104_729) % 65_521) / 65_521.0),
        ),
    ];
    let call = hierarchy::KEPT.call([]).unwrap();
    for (name, (n, pairs)) in graphs {
        let lists = Plain::from_pairs(n, &pairs);
        let csr = lists.csr();
        let entries = lists.targets.len();
        let free = Memory::unlimited();
        let ends = lists.offsets.windows(2);
        let from = (0..n)
            .zip(ends)
            .flat_map(|(u, at)| (at[0]..at[1]).map(move |_| u));
        let pairs = from.zip(&lists.targets).map(|(u, &v)| (u.min(v), u.max(v)));
        let pairs: Vec<_> = pairs.collect();
        for (how, weight) in weighted {
            let what = format!("{name}, {how}");
            let weight_of = |e: usize| weight.map_or(1.0, |w| w(pairs[e].0, pairs[e].1));
            let weights = NodeArray::try_from_fn(&free, "test", entries, weight_of).unwrap();
            let options = hierarchy::options(call.args());
            let run = |limit, room| {
                let budget = Arc::new(Budget::new(limit));
                let memory = Memory::from(Arc::clone(&budget));
                let checkpoint = Watched {
                    budget: Arc::clone(&budget),
                    room,
                    said: Mutex::default(),
                };
                let mut writer = file::undirected(&lists.offsets, &lists.targets);
                let graph = writer.graph_identity().unwrap();
                let key = match weight {
                    Some(_) => hierarchy::weighted_key(graph, &options, PairWeight::Edges),
                    None => hierarchy::key(graph, &options),
                };
                let key = key.unwrap();
                let run = || {
                    EdgeMap::with(&csr, &free, Settings::default(), |plan| {
                        let lanes = KernelInput {
                            checkpoint: &checkpoint,
                            ..KernelInput::out(&plan, false)
                                .weighted([weight.map(|_| &weights), None])
                        };
                        let to = (&mut writer, &key, &Provenance::default as _);
                        hierarchy::keep(call.args(), &lanes, &memory, to)
                    })
                };
                let ran = on(4, run);
                let said = checkpoint.said.into_inner().unwrap();
                (ran, budget.peak(), said, (writer, key))
            };
            let (ran, _, said, (mut writer, key)) = run(u64::MAX, u64::MAX);
            let kept = ran.unwrap_or_else(|e| panic!("{what}: {e}"));
            writer.commit().unwrap();
            let bytes = writer.into_sink().into_inner();
            let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let found = Hierarchy::find(&file, &key).unwrap().unwrap();
            let settings = Settings::default();
            let of = match weight {
                Some(_) => EdgeWeights::Pairs(weights.as_slice().unwrap()),
                None => EdgeWeights::Unit,
            };
            let expected = leiden_weighted(&csr, of, &free, settings, &options).unwrap();
            assert_eq!(
                found.levels() as usize,
                expected.levels.len().max(1),
                "{what}"
            );
            let was = (expected.count, expected.modularity.to_bits());
            assert_eq!((kept.count, kept.modularity.to_bits()), was, "{what}");
            assert_eq!(found.count(1).unwrap(), kept.count, "{what}");
            let counts = Counts {
                nodes: n,
                entries: entries as u64,
                max_degree: 0,
                directed: false,
                in_lists: false,
                weighted: weight.is_some(),
                repeats: false,
                workers: 4,
            };
            let work = call.work(&counts);
            let exact = work.holders();
            let exact = exact.filter(|h| ![QUOTIENTS, "pair weights"].contains(&h.name));
            let exact: u64 = exact.map(|h| h.least(&counts)).sum();
            let needs = |said: &[(Holds, u64)]| said.iter().map(|s| s.0.least).max().unwrap();
            let mut room = needs(&said[..1]);
            loop {
                let (ran, peak, said, _) = run(exact + room + BUFFERS, room);
                let least = needs(&said);
                match ran {
                    Ok(again) => {
                        assert_eq!(again, kept, "{what}");
                        assert!(peak <= exact + room + BUFFERS, "{what}: {peak}");
                        break;
                    }
                    Err(e) => assert!(least > room, "{what}, with room for {room}: {e}"),
                }
                room = least;
            }
            if room > 0 {
                let (ran, ..) = run(exact + room + BUFFERS, room - 1);
                assert!(ran.is_err(), "{what}, with room for less than {room} bytes");
            }
        }
    }
}

/// [`map::keep`] writes the file of [`map::build_weighted`] and [`map::store_weighted`] on the graph
/// and the weights of a run, with weights and without. Kills one
/// that drops the weights.
#[test]
fn a_tree_that_is_kept_in_one_call_is_the_one_built_and_stored() {
    let (n, pairs) = sparse_planted(12, 40, 8, 2, 5);
    let lists = Plain::from_pairs(n, &pairs);
    let (csr, free, s) = (lists.csr(), Memory::unlimited(), Settings::default());
    let entries = lists.targets.len();
    // Both entries of a pair have its weight.
    let ends = (0..n).zip(lists.offsets.windows(2));
    let from = ends.flat_map(|(u, at)| (at[0]..at[1]).map(move |_| u));
    let of_pair: Vec<_> = (from.zip(&lists.targets))
        .map(|(u, &v)| 1.0 + f64::from((u + v) % 7))
        .collect();
    let weights = NodeArray::try_from_fn(&free, "test", entries, |e| of_pair[e]).unwrap();
    let options = MapOptions::default();
    let mut files = Vec::new();
    for weighted in [false, true] {
        let of = match weighted {
            true => EdgeWeights::Pairs(&of_pair),
            false => EdgeWeights::Unit,
        };
        let found = leiden_weighted(&csr, of, &free, s, &options.leiden).unwrap();
        let partition = found.membership.as_slice().unwrap();
        let new = || {
            let writer = file::undirected(&lists.offsets, &lists.targets);
            let graph = writer.graph_identity().unwrap();
            let key = match weighted {
                true => map::weighted_key(graph, &options, PairWeight::Edges),
                false => map::key(graph, &options),
            };
            (writer, key.unwrap())
        };
        let about = Provenance {
            engine: "test".into(),
            ..Provenance::default()
        };
        let (mut kept, key) = new();
        EdgeMap::with(&csr, &free, s, |plan| {
            let lanes =
                KernelInput::out(&plan, false).weighted([weighted.then_some(&weights), None]);
            map::keep(
                &lanes,
                &free,
                (partition, &options),
                (&mut kept, &key, &|| about.clone()),
            )
        })
        .unwrap();
        kept.commit().unwrap();
        let (mut stored, key) = new();
        let tree = map::build_weighted((&csr, of), &free, s, partition, &options).unwrap();
        map::store_weighted(&mut stored, &key, &about, (&csr, of), &free, s, &tree).unwrap();
        stored.commit().unwrap();
        let [kept, stored] = [kept, stored].map(|w| w.into_sink().into_inner());
        assert!(kept == stored, "weighted {weighted}");
        files.push(kept);
    }
    assert!(files[0] != files[1], "the weights change nothing");
}

/// The bytes that the entry declares, holder by holder, are the same on 1 thread and on
/// 16; on more, only the tables of the workers grow, by one a thread. What the buffers of
/// the readers take is not the entry's: the planner adds it.
#[test]
fn only_the_tables_grow_with_the_threads() {
    let [entry] = operations()[..] else {
        unreachable!("one operation")
    };
    let counts = |workers| Counts {
        nodes: 4_000_000,
        entries: 69_000_000,
        max_degree: 15_000,
        directed: false,
        in_lists: false,
        weighted: false,
        repeats: false,
        workers,
    };
    for call in entry.variants(0) {
        let holders = |workers| -> Vec<(&str, u64, Option<u64>)> {
            let (counts, work) = (counts(workers), call.work(&counts(workers)));
            let of = |h: &Holder| (h.name, h.least(&counts), h.most(&counts));
            work.holders().map(of).collect()
        };
        assert_eq!(holders(1), holders(16));
        let mut tables = 0;
        let more = holders(16).into_iter().zip(holders(32)).zip(holders(48));
        for ((on_16, on_32), on_48) in more {
            if on_16.0 == "community tables" {
                let more = on_32.1 - on_16.1;
                assert!(more > 0 && more == on_48.1 - on_32.1);
                // 16 tables of at most 2^16 slots of 20 bytes.
                assert!(more <= (16 * 20) << 16, "{more}");
                tables += 1;
            } else {
                assert!(on_16 == on_32 && on_32 == on_48, "{}", on_16.0);
            }
        }
        assert_eq!(tables, 1);
    }
}

/// The plan says what each quality costs: the most times that it reads the lists, which is once
/// for the strengths and 26 times in each iteration; and for `high`, where it is long, the time
/// beside that of the default.
#[test]
fn the_plan_says_what_a_quality_costs() {
    let [entry] = operations()[..] else {
        unreachable!("one operation")
    };
    let counts = Counts {
        nodes: 1_000,
        entries: 10_000,
        max_degree: 100,
        directed: false,
        in_lists: false,
        weighted: false,
        repeats: false,
        workers: 4,
    };
    let default = entry.call([]).unwrap();
    for (quality, step, most) in [
        ("low", "find communities", 26),
        ("normal", "find communities", 3 * 26),
        (
            "high",
            "find communities, about 3 × the time of normal",
            10 * 26,
        ),
    ] {
        let work = default
            .with("quality", Value::Choice(quality))
            .unwrap()
            .work(&counts);
        let [stage] = &work.stages[..] else {
            panic!("{work:?}")
        };
        let times: Vec<Times> = stage.passes.iter().map(|p| p.times).collect();
        assert_eq!(
            times,
            [Times::exactly(1), Times::Between(4, most)],
            "{quality}"
        );
        assert_eq!(stage.step, step);
        assert_eq!(work == default.work(&counts), quality == "normal");
    }
}
