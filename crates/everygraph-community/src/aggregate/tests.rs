// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The quotient graph against its definition, and the cut of its build into tasks.

use std::fmt;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use everygraph_core::{Budget, InsufficientBudget, MemoryAccountant, MemoryKind, Pages};
use everygraph_kernels::edge_map::Settings;
use everygraph_oracle::rng::SplitMix64;

use super::*;
use crate::recorded::{cliques, hubs};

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

/// A budget that says whether the encoded rows of the quotient graph are held when the
/// last of its arrays is reserved: then the arrays are decoded from them, and one pass
/// over the lists builds the graph.
struct Watched {
    budget: Budget,
    rows: AtomicU64,
    one_pass: Mutex<Option<bool>>,
}

impl fmt::Debug for Watched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.budget.fmt(f)
    }
}

impl MemoryAccountant for Watched {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        self.budget.try_reserve(purpose, kind, bytes)?;
        if purpose == "quotient rows" {
            self.rows.fetch_add(bytes, Relaxed);
        }
        if purpose == "quotient weights" {
            *self.one_pass.lock().unwrap() = Some(self.rows.load(Relaxed) > 0);
        }
        Ok(())
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        if purpose == "quotient rows" {
            self.rows.fetch_sub(bytes, Relaxed);
        }
        self.budget.release(purpose, kind, bytes);
    }

    fn available(&self) -> u64 {
        self.budget.available()
    }

    fn pages(&self) -> Pages {
        self.budget.pages()
    }
}

/// The quotient graph of `map` on `threads` threads under a budget of `limit` bytes,
/// whether one pass built it, and the peak of what it reserved.
fn build(
    (offsets, targets, _): &Lists,
    w: Weights<'_>,
    d: DenseRef<'_>,
    threads: usize,
    limit: u64,
) -> Result<(Lists, bool, u64), Error> {
    let watched = Arc::new(Watched {
        budget: Budget::new(limit),
        rows: AtomicU64::new(0),
        one_pass: Mutex::new(None),
    });
    let memory = Memory::from(Arc::clone(&watched));
    let csr = Raw::new(offsets, targets)?;
    let run = || {
        EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
            let (q, k) = quotient(&plan, &memory, w, d)?;
            let rows = (0..d.count as usize).flat_map(|c| q.row(c));
            let (targets, weights) = rows.unzip();
            let q: Lists = (q.offsets.iter().copied().collect(), targets, weights);
            let row = |c: usize| q.2[ix(q.0[c])..ix(q.0[c + 1])].iter().sum::<u64>();
            assert!(k.of.iter().enumerate().all(|(c, &k)| k == row(c)));
            Ok::<_, Error>(q)
        })
    };
    let q = par::with_threads(NonZeroUsize::new(threads).unwrap(), run).unwrap()?;
    let one_pass = watched.one_pass.lock().unwrap().unwrap();
    Ok((q, one_pass, watched.budget.peak()))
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
/// twice and from two where it does not.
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
            let (q, one_pass, _) = build(&lists, w, d, threads, u64::MAX).unwrap();
            assert!(q == expected, "{name}, {threads} threads");
            assert!(one_pass, "{name}, {threads} threads");
        }
        // The smallest budget that holds the rows twice, and the smallest that builds the
        // graph at all.
        let least = |holds: &dyn Fn(u64) -> bool| {
            let (mut low, mut high) = (0, build(&lists, w, d, 1, u64::MAX).unwrap().2);
            while high - low > 1 {
                let mid = low.midpoint(high);
                *(if holds(mid) { &mut high } else { &mut low }) = mid;
            }
            high
        };
        let twice = least(&|limit| build(&lists, w, d, 1, limit).is_ok_and(|(_, one, _)| one));
        let once = least(&|limit| build(&lists, w, d, 1, limit).is_ok());
        assert!(once < twice, "{name}: {once} and {twice}");
        for (limit, passes) in [(twice, true), (twice - 1, false), (once, false)] {
            let (q, one_pass, peak) = build(&lists, w, d, 1, limit).unwrap();
            assert!(q == expected, "{name}, {limit} bytes");
            assert_eq!(one_pass, passes, "{name}, {limit} bytes");
            assert!(peak <= limit);
        }
        assert!(matches!(
            build(&lists, w, d, 1, once - 1),
            Err(Error::Memory(_))
        ));
        for threads in [4, 16] {
            let (q, ..) = build(&lists, w, d, threads, once).unwrap();
            assert!(q == expected, "{name}, {threads} threads, {once} bytes");
        }
    }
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
