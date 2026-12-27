// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The quotient graph against its definition, and the cut of its build into tasks.

use std::sync::Arc;

use everygraph_core::Budget;
use everygraph_kernels::edge_map::Settings;
use everygraph_oracle::rng::SplitMix64;

use super::*;
use crate::recorded::{cliques, hubs};
use crate::table;

/// The offsets, the targets and the weights of a graph.
type Lists = (Vec<u64>, Vec<u32>, Vec<u64>);

/// The quotient graph of `map` by its definition: a row for each community in the order of
/// their smallest nodes, its keys where its members' lists, in order, first name them.
fn by_definition((offsets, targets, weights): &Lists, map: &[u32], count: usize) -> Lists {
    let mut members: Vec<Vec<usize>> = (0..count).map(|_| Vec::new()).collect();
    for (v, &c) in map.iter().enumerate() {
        members[c as usize].push(v);
    }
    let mut q: Lists = ((0..1).collect(), Vec::new(), Vec::new());
    // Where the row being built holds each key.
    let mut at: Vec<Option<usize>> = map[..count].iter().map(|_| None).collect();
    for lists in &members {
        let start = q.1.len();
        for e in lists.iter().flat_map(|&v| offsets[v]..offsets[v + 1]) {
            let (key, w) = (map[targets[ix(e)] as usize], weights[ix(e)]);
            if let Some(i) = at[key as usize] {
                q.2[i] += w;
            } else {
                at[key as usize] = Some(q.1.len());
                q.1.push(key);
                q.2.push(w);
            }
        }
        q.0.push(widen(q.1.len()));
        for &key in &q.1[start..] {
            at[key as usize] = None;
        }
    }
    q
}

/// The quotient graph of `map` on `threads` threads under a budget of `limit` bytes, whose
/// count may `keep` the rows, whether one pass built it, and the peak of what it reserved.
fn build(
    (offsets, targets, _): &Lists,
    w: Weights<'_>,
    d: DenseRef<'_>,
    threads: usize,
    (limit, keep): (u64, bool),
) -> Result<(Lists, bool, u64), Error> {
    let budget = Arc::new(Budget::new(limit));
    let memory = Memory::from(Arc::clone(&budget));
    let csr = Raw::new(offsets, targets)?;
    let run = || {
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let tables = Tables::new(&memory, plan.nodes(), csr.entries())?;
            let (q, k) = quotient_with(&plan, &memory, w, d, &tables, keep, &|_, _| Ok(()))?;
            let one_pass = q.passes == 1;
            let rows = (0..d.count as usize).flat_map(|c| q.row(c));
            let (targets, weights) = rows.unzip();
            let q: Lists = (q.offsets.iter().copied().collect(), targets, weights);
            let row = |c: usize| q.2[ix(q.0[c])..ix(q.0[c + 1])].iter().sum::<u64>();
            assert!(k.of.iter().enumerate().all(|(c, &k)| k == row(c)));
            Ok::<_, Error>((q, one_pass))
        })
    };
    let (q, one_pass) = par::with_threads(NonZeroUsize::new(threads).unwrap(), run).unwrap()?;
    Ok((q, one_pass, budget.peak()))
}

/// The partition of `n` nodes that `of` gives, its communities numbered by their smallest
/// nodes, and their number.
fn numbered(of: impl Fn(u32) -> u32, n: u32) -> (Vec<u32>, u32) {
    let mut ids: Vec<Option<u32>> = (0..n).map(|_| None).collect();
    let mut count = 0;
    let number = |v| {
        *ids[of(v) as usize].get_or_insert_with(|| {
            count += 1;
            count - 1
        })
    };
    let map = (0..n).map(number).collect();
    (map, count)
}

/// On rows that a worker's table holds, on rows with more keys than it has room for, on
/// lists longer than a piece, and on communities of more entries than one task: the array
/// of the definition, at any thread count, from one pass where the budget holds the rows
/// twice and from two where it does not, in every budget that holds two passes.
#[test]
fn the_quotient_graph_is_its_definition_in_one_pass_and_in_two() {
    // Each triangle of the hubs is a community, and the hubs apart or together.
    let triangles = |v: u32| if v < 3 { v } else { 3 + (v - 3) / 3 };
    let together = |v: u32| triangles(v).max(2);
    let blocks: Vec<u32> = (0..500).map(|b| 3 + b % 23).collect();
    let cases: [(&str, _, &dyn Fn(u32) -> u32); 6] = [
        ("hubs apart", hubs(3, 36_000), &triangles),
        ("hubs together", hubs(3, 36_000), &together),
        ("a hub beside a leaf", hubs(3, 36_000), &|v| {
            if v == 4 { 0 } else { v }
        }),
        ("three groups", cliques(&[700, 90, 80, 70], 3, 5), &|v| {
            v % 3
        }),
        ("one large group", cliques(&[700, 90, 80, 70], 3, 5), &|v| {
            v.saturating_sub(699)
        }),
        ("many groups", cliques(&blocks, 2, 9), &|v| v / 5),
    ];
    let runs = cases.into_iter().flat_map(|(name, (o, t), of)| {
        [false, true].map(|heavy| (name, (o.clone(), t.clone()), of, heavy))
    });
    for (name, (offsets, targets), of, heavy) in runs {
        // Each entry 1, held in 4 bytes; or a weight whose sums need 8. Not symmetric: a
        // quotient does not ask for it, and a sum taken twice shows.
        let mut rng = SplitMix64::new(widen(targets.len()));
        let weight = |_| if heavy { rng.below(1 << 40) } else { 1 };
        let weights: Vec<u64> = targets.iter().map(weight).collect();
        let lists = (offsets, targets, weights);
        let w = if heavy {
            Weights::Entries(&lists.2)
        } else {
            Weights::Unit
        };
        let (map, count) = numbered(of, id(lists.0.len() - 1));
        let d = DenseRef { map: &map, count };
        let expected = by_definition(&lists, &map, count as usize);
        let name = format!("{name}, heavy {heavy}");
        for threads in [1, 4, 16] {
            let (q, one_pass, _) = build(&lists, w, d, threads, (u64::MAX, true)).unwrap();
            assert!(q == expected, "{name}, {threads} threads");
            assert!(one_pass, "{name}, {threads} threads");
        }
        // The smallest budget that holds the rows twice, and the smallest that builds the
        // graph at all, which rows that are kept do not raise.
        let least = |holds: &dyn Fn(u64) -> bool| {
            let (mut low, mut high) = (0, build(&lists, w, d, 1, (u64::MAX, true)).unwrap().2);
            while high - low > 1 {
                let mid = low.midpoint(high);
                *(if holds(mid) { &mut high } else { &mut low }) = mid;
            }
            high
        };
        let twice =
            least(&|limit| build(&lists, w, d, 1, (limit, true)).is_ok_and(|(_, one, _)| one));
        let once = least(&|limit| build(&lists, w, d, 1, (limit, false)).is_ok());
        assert!(once < twice, "{name}: {once} and {twice}");
        for part in 0..16 {
            let limit = once + (twice - once) * part / 16;
            let built = build(&lists, w, d, 1, (limit, true));
            assert!(built.is_ok(), "{name}, {limit} of {once} to {twice} bytes");
        }
        for (limit, passes) in [(twice, true), (twice - 1, false), (once, false)] {
            let (q, one_pass, peak) = build(&lists, w, d, 1, (limit, true)).unwrap();
            assert!(q == expected, "{name}, {limit} bytes");
            assert_eq!(one_pass, passes, "{name}, {limit} bytes");
            assert!(peak <= limit);
        }
        assert!(matches!(
            build(&lists, w, d, 1, (once - 1, true)),
            Err(Error::Memory(_))
        ));
        for threads in [4, 16] {
            let (q, ..) = build(&lists, w, d, threads, (once, true)).unwrap();
            assert!(q == expected, "{name}, {threads} threads, {once} bytes");
        }
    }
}

/// Where the rows do not fit beside the arrays, the count finds it before it has encoded
/// them all: it holds the room of the arrays while it counts. On one thread: each other
/// thread may have encoded a task more when the first finds no room. Kills a count that
/// keeps every row first and drops them when the arrays do not fit.
#[test]
fn a_count_without_room_stops_keeping_its_rows() {
    let sizes: Vec<u32> = (0..2000).map(|b| 3 + b % 23).collect();
    let (offsets, targets) = cliques(&sizes, 2, 9);
    let (map, count) = numbered(|v| v / 5, id(offsets.len() - 1));
    let d = DenseRef { map: &map, count };
    let run = |limit| {
        let budget = Arc::new(Budget::new(limit));
        let memory = Memory::from(Arc::clone(&budget));
        let csr = Raw::new(&offsets, &targets).unwrap();
        let q = par::with_threads(NonZeroUsize::MIN, || {
            EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                quotient(&plan, &memory, Weights::Unit, d)
            })
        });
        let q = q.unwrap();
        let rows = budget.report().purposes;
        let rows = rows.iter().find(|p| p.purpose == "quotient rows");
        (
            q.unwrap().0.passes,
            rows.map_or(0, |p| p.peak),
            budget.peak(),
        )
    };
    let (once, all, peak) = run(u64::MAX);
    let (twice, held, _) = run(peak - all / 2);
    assert_eq!((once, twice), (1, 2));
    assert!(0 < held && held < all / 10 * 9, "{held} of {all}");
}

/// Every thread builds together the rows of more keys than a worker's table holds and
/// those of more than [`WHOLE`] entries, and no other.
#[test]
fn the_rows_set_aside_are_the_wide_and_the_long() {
    let cases: [(_, &dyn Fn(u32) -> u32, u32); 2] = [
        (hubs(3, 36_000), &|v| v, 3),
        // The first and the second group of 700 have more than `WHOLE` entries, the third
        // of 500 has fewer.
        (cliques(&[700, 700, 500], 0, 5), &|v| (v / 700).min(2), 2),
    ];
    for ((offsets, targets), of, most) in cases {
        let (map, count) = numbered(of, id(offsets.len() - 1));
        let d = DenseRef { map: &map, count };
        let csr = Raw::new(&offsets, &targets).unwrap();
        let memory = Memory::unlimited();
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let tables = Tables::new(&memory, plan.nodes(), csr.entries())?;
            let build = Build::new(&plan, &memory, Weights::Unit, d, &tables)?;
            let rows = build.count(false)?;
            let expected: Vec<u32> = (0..most).collect();
            assert_eq!(rows.aside[..], expected[..]);
            Ok::<_, Error>(())
        })
        .unwrap();
    }
}

/// Weights of 4 bytes are for a total below 2^32: the entries, and one more for a loop at
/// each node.
#[test]
fn narrow_weights_are_for_totals_below_2_to_the_32() {
    let most = u64::from(u32::MAX);
    assert!(Weights::Unit.narrow(5, most - 5) && !Weights::Unit.narrow(5, most - 4));
    assert!(Weights::Narrow(&[]).narrow(u32::MAX, u64::MAX));
    assert!(!Weights::Entries(&[]).narrow(1, 1));
}

/// A run counts a table for each task that can hold one at the same time, on graphs on and
/// beside both edges of the rule that one table is enough: 1,024 nodes, and the work of
/// one task. Kills a count that leaves out the members, and an edge moved by one.
#[test]
fn the_tables_counted_are_enough_for_the_tasks() {
    let mut alone = 0;
    for n in [128_u32, 129, 1022, 1023, 1024, 1025] {
        let nodes = u64::from(n);
        let edges = [TASK - nodes, TASK].into_iter().flat_map(|e| e - 1..=e + 1);
        for entries in edges.filter(|e| e.div_ceil(nodes) <= nodes) {
            // Lists of nearly one length, each of the first nodes.
            let length = |v| entries / nodes + u64::from(v < entries % nodes);
            let targets: Vec<u32> = (0..nodes).flat_map(|v| 0..id(ix(length(v)))).collect();
            let mut offsets: Vec<u64> = (0..1).collect();
            offsets.extend((0..nodes).scan(0, |at, v| {
                *at += length(v);
                Some(*at)
            }));
            let csr = Raw::new(&offsets, &targets).unwrap();
            let memory = Memory::unlimited();
            // Each node a community, and one community of all.
            for of in [|v| v, |_| 0] {
                let (map, count) = numbered(of, n);
                let d = DenseRef { map: &map, count };
                let tasks = EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
                    let tables = Tables::new(&memory, n, csr.entries())?;
                    let build = Build::new(&plan, &memory, Weights::Unit, d, &tables)?;
                    Ok::<_, Error>(widen(build.tasks.len() - 1))
                });
                let tasks = tasks.unwrap();
                for threads in [1, 2, 16] {
                    let counted = table::count(nodes, entries, threads);
                    let what = format!("{n} nodes, {entries} entries, {threads} threads");
                    assert!(
                        tasks.min(threads) <= counted,
                        "{what}: {tasks} and {counted}"
                    );
                    // The passes over the lists cut a frontier of 1,024 nodes too.
                    assert_eq!(counted == 1, n < 1024 && nodes + entries <= TASK, "{what}");
                    alone += u32::from(counted == 1);
                }
            }
        }
    }
    assert!(alone > 0);
}

/// Tasks of items whose work spans six orders of magnitude: they cover the items in order,
/// each without its last item is under a task's work, and there are never more than
/// [`TASKS`]. An item that fills a task to the last entry is its last.
#[test]
fn a_task_ends_at_the_item_that_fills_it() {
    let mut rng = SplitMix64::new(259);
    let mut most = 0;
    for case in 0..300_u32 {
        let count = ix(rng.below(3000));
        let bits = rng.below(8 + u64::from(case % 24));
        let mut before: Vec<u64> = (0..1).collect();
        for _ in 0..count {
            let size = 1 << rng.below(bits + 1);
            let work = rng.below(size);
            before.push(before.last().unwrap() + work);
        }
        let starts = cut(count, |i| before[i]);
        let task = TASK.max(before[count].div_ceil(TASKS));
        assert_eq!((starts[0], *starts.last().unwrap()), (0, count));
        for w in starts.windows(2) {
            assert!(w[0] < w[1], "an empty task");
            assert!(before[w[1] - 1] - before[w[0]] < task);
        }
        assert!(widen(starts.len()) <= TASKS + 1);
        most = most.max(starts.len());
    }
    assert!(most > 100, "{most} tasks at most");
    let quarters = |i| widen(i) * (TASK / 4);
    assert!(cut(10, quarters).into_iter().eq([0, 4, 8, 10]));
}
