// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The drivers over every source built in memory, for Miri; and the parts of
//! [`EdgeMap::push_set`].

use std::ops::ControlFlow;
use std::sync::Arc;

use everygraph_core::{Budget, ByteSource, MemorySource, par};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, encode};
use everygraph_io::faults::{self, Faulty};

use super::*;

/// Bytes in memory that a stream reads as it reads a file: `Faulty` lends no slice.
fn unmapped(bytes: &[u8]) -> Faulty<MemorySource<&[u8]>> {
    Faulty::new(MemorySource::new(bytes), faults::FaultPlan::NONE)
}

#[test]
fn block_nodes_follow_the_node_count_only() {
    assert_eq!(block_nodes(0), MIN_BLOCK);
    assert_eq!(block_nodes(1000), MIN_BLOCK);
    assert_eq!(block_nodes(64 * 4096 + 1), 128);
    assert_eq!(block_nodes(3_072_441), 1024);
    assert_eq!(block_nodes(u32::MAX), MAX_BLOCK);
}

/// Each block ends after the most nodes of a block, or after the node whose list takes
/// it past the entries of four times that many nodes of average degree, and not before; there are
/// at most `blocks(n)`. Tasks are whole blocks, in order, covering every node, whatever
/// the chunk size; a task of more than one block ends at the first block past its
/// chunk, or past the share of the entries that keeps the tasks within `MAX_TASKS`, and
/// there are at most `MAX_TASKS + 1`. On lists of every length, hubs in a row among them,
/// without entries, and in more blocks than `MAX_TASKS`, hubs ending some early (not
/// under Miri).
#[test]
fn tasks_are_whole_blocks_cut_by_entries() {
    let many = if cfg!(miri) { 0 } else { 1 << 18 };
    for (n, hubs) in [
        (0, 0),
        (1, 0),
        (1000, 0),
        (1000, 40),
        (5000, 300),
        (70_000, 3),
        (many, 3),
    ] {
        let offsets: Vec<u64> = (0..=u64::from(n))
            .scan(0, |sum, v| {
                let at = *sum;
                *sum += if v % 997 < hubs { 600 + v % 7 } else { v % 7 };
                Some(at)
            })
            .collect();
        let targets: Vec<u32> = (0..offsets[ix(n.into())])
            .map(|e| u32::try_from(e % u64::from(n)).unwrap())
            .collect();
        let csr = Raw::new(&offsets, &targets).unwrap();
        let expected = EdgeMap::with(&csr, &Memory::unlimited(), Settings::default(), |plan| {
            let blocks = Vec::from(plan.block_starts().unwrap());
            assert_eq!(blocks.len() - 1, ix(plan.block_count().into()));
            blocks
        });
        let b = ix(block_nodes(n).into());
        let most = (offsets[ix(n.into())] * 4 * b as u64).div_ceil(u64::from(n.max(1)));
        let entries = |v: u32| offsets[ix(v.into())];
        assert!(
            expected.len() - 1 <= ix(blocks(n).into()),
            "n {n}: {}",
            expected.len()
        );
        assert_eq!((expected[0], expected.last()), (0, Some(&n)));
        for w in expected.windows(2) {
            let (s, e) = (w[0], w[1]);
            assert!(s < e && ix((e - s).into()) <= b, "n {n}: {s}..{e}");
            assert!(
                entries(e - 1) - entries(s) <= most,
                "n {n}: {s}..{e} passed earlier"
            );
            if e < n && ix((e - s).into()) < b {
                assert!(
                    entries(e) - entries(s) > most,
                    "n {n}: {s}..{e} ended early"
                );
            }
        }
        for chunk in [1, 64, 1000, 1 << 16, u64::MAX] {
            let settings = Settings {
                chunk_entries: chunk,
                ..Settings::default()
            };
            let chunk = chunk.max(entries(n).div_ceil(MAX_TASKS.into()));
            EdgeMap::with(&csr, &Memory::unlimited(), settings, |plan| {
                let count = u32::try_from(expected.len() - 1).unwrap();
                if n == many {
                    assert!(count > MAX_TASKS || cfg!(miri), "{count} blocks");
                }
                let tasks = plan.tasks.len() - 1;
                assert!(tasks <= ix(MAX_TASKS.into()) + 1, "n {n}: {tasks} tasks");
                assert_eq!(plan.tasks.first().map(|t| t.1), Some(0));
                assert_eq!(plan.tasks.last(), Some(&(n, count)));
                for t in plan.tasks.windows(2) {
                    let (first, end) = (ix(t[0].1.into()), ix(t[1].1.into()));
                    assert!(first < end);
                    assert_eq!((t[0].0, t[1].0), (expected[first], expected[end]));
                    let at = |b: usize| entries(expected[b]);
                    assert!(end - first == 1 || at(end - 1) - at(first) < chunk);
                    assert!(end == expected.len() - 1 || at(end) - at(first) >= chunk);
                }
            });
        }
    }
}

/// A small graph: node `v` lists `v + 1 .. v + 1 + v % 4` (mod `n`), and node `bad`
/// lists `n + 5` if `bad` is given.
fn lists(n: u32, bad: Option<u32>) -> (Vec<u64>, Vec<u32>) {
    let (mut offsets, mut targets) = (vec![0], Vec::new());
    for v in 0..n {
        if bad == Some(v) {
            targets.push(n + 5);
        } else {
            let mut list: Vec<u32> = (1..=v % 4).map(|k| (v + k) % n).collect();
            list.sort_unstable();
            list.dedup();
            targets.extend(list);
        }
        offsets.push(targets.len() as u64);
    }
    (offsets, targets)
}

/// Every driver, over every source built in memory: each target indexes a
/// `PerNode`, so Miri sees every unchecked read the drivers allow.
/// [`lists`] with node 7 listing every node: longer than a run and than a prefix.
fn with_hub(n: u32) -> (Vec<u64>, Vec<u32>) {
    let (offsets, targets) = lists(n, None);
    let (mut o, mut t) = (vec![0], Vec::new());
    for v in 0..ix(n.into()) {
        if v == 7 {
            t.extend(0..n);
        } else {
            t.extend_from_slice(&targets[ix(offsets[v])..ix(offsets[v + 1])]);
        }
        o.push(t.len() as u64);
    }
    (o, t)
}

fn drive<S: Source>(source: &S, offsets: &[u64]) -> Result<[u64; 5], Error> {
    let memory = Memory::unlimited();
    let settings = Settings {
        chunk_entries: 16,
        batch_entries: 5,
        prefetch: true,
        alternate: true,
    };
    EdgeMap::with(source, &memory, settings, |plan| {
        let values: Vec<u64> = (0..u64::from(plan.nodes())).collect();
        let per = plan.per_node(&values)?;
        let mut out: Vec<u64> = values.iter().map(|_| 0).collect();
        let scanned: u64 = plan.scan(&mut out[..], all, |acc: &mut u64, out, i, row, w| {
            out[i] = row.list.iter().map(|&u| per[u]).sum();
            *acc += out[i];
            if let Some(&u) = row.list.first() {
                let side = w.lists.get(u).expect("a good list");
                *acc += side.list.iter().map(|&t| per[t]).sum::<u64>();
            }
            assert_eq!(row.first_entry, offsets[row.node.index()]);
        })?;
        let few = |v: Node<'_>| v.get().is_multiple_of(5);
        let filtered: u64 = plan.scan((), few, |acc: &mut u64, (), _, row, _| {
            *acc += row.list.iter().map(|&u| per[u]).sum::<u64>() + per[row.node];
        })?;
        let scanned = scanned ^ filtered << 32;
        let frontier: Vec<Node<'_>> = (0..plan.nodes())
            .filter_map(|v| plan.node(v))
            .filter(|v| v.get() % 3 != 0)
            .collect();
        let pushed: u64 = plan.frontier(&frontier, |acc: &mut u64, row, _| {
            *acc += row.list.iter().map(|&u| per[u]).sum::<u64>();
        })?;
        let degrees: u64 = plan.vertices((), |acc: &mut u64, (), _, v, d| {
            *acc += per[v] * u64::from(d);
        })?;
        let mut set = plan.node_set(&memory)?;
        frontier.iter().for_each(|&v| _ = set.insert(v));
        let parts: u64 = plan.push_set(
            &mut set,
            frontier.len() as u64,
            || (),
            |acc: &mut u64, row, w| {
                *acc += row.list.iter().map(|&u| per[u]).sum::<u64>() + row.first_entry;
                if let Some(&u) = row.list.last() {
                    *acc += w.lists.get(u).expect("a good list").list.len() as u64;
                }
            },
        )?;
        let until: u64 = plan.scan_until((), all, |acc: &mut u64, (), _, row| {
            *acc += row.list.iter().map(|&u| per[u]).sum::<u64>() + row.first_entry;
            if row.node.get() % 2 == 1 {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })?;
        Ok([scanned, pushed, degrees, parts, until])
    })
}

#[test]
fn drivers_over_every_source_in_memory() {
    // The hub's list is a little longer than a part.
    let n = u32::try_from(PART_ENTRIES + 76).unwrap();
    let (offsets, targets) = with_hub(n);
    let encoded = encode(&offsets, &targets).unwrap();
    let index = AdjacencyIndex::parse(&encoded.index).unwrap();
    let data = MemorySource::new(encoded.data.clone());
    let unmapped = unmapped(&encoded.data);
    let csr = drive(&Raw::new(&offsets, &targets).unwrap(), &offsets).unwrap();
    let heap = Adjacency::new(&index, &encoded.data).unwrap();
    assert_eq!(drive(&Compressed::new(heap), &offsets).unwrap(), csr);
    let mapped = Compressed::mapped(&index, &data).unwrap();
    assert_eq!(drive(&mapped, &offsets).unwrap(), csr);
    // In one part, and in parts a little longer than the hub's list: lists are never cut.
    for part in [u64::MAX >> 8, u64::from(n) + 100] {
        let raw = Raw::decode_in_parts(&heap, &Memory::unlimited(), part).unwrap();
        assert_eq!(drive(&raw, &offsets).unwrap(), csr, "parts of {part}");
    }
    for data in [&data as &(dyn ByteSource + Sync), &unmapped] {
        let streamed = Compressed::streamed(&index, data, 0).unwrap();
        assert_eq!(drive(&streamed, &offsets).unwrap(), csr);
    }
}

/// The view of `offsets`/`targets` that keeps the nodes `node` allows and the
/// entries `entry` allows, by its definition (module `view`): its lists, and the
/// bitsets that select it.
#[allow(clippy::type_complexity)]
fn filtered(
    offsets: &[u64],
    targets: &[u32],
    node: impl Fn(u32) -> bool,
    entry: Option<&dyn Fn(u64) -> bool>,
) -> ((Vec<u64>, Vec<u32>), NodeArray<u64>, Option<NodeArray<u64>>) {
    let n = u32::try_from(offsets.len() - 1).unwrap();
    let memory = Memory::unlimited();
    let bits = |len: u64, f: &dyn Fn(u64) -> bool| {
        let mut b = NodeArray::try_from_fn(&memory, "test", ix(len.div_ceil(64)), |_| 0).unwrap();
        for i in (0..len).filter(|&i| f(i)) {
            b.as_mut_slice().unwrap()[ix(i / 64)] |= 1 << (i % 64);
        }
        b
    };
    let kept = |v: u32, e: u64| {
        let t = targets[ix(e)];
        node(v) && node(t) && entry.is_none_or(|f| f(e))
    };
    let mut touched: Vec<bool> = (0..n).map(|_| entry.is_none()).collect();
    for v in 0..n {
        for e in offsets[ix(v.into())]..offsets[ix(v.into()) + 1] {
            if kept(v, e) {
                touched[ix(v.into())] = true;
                touched[ix(targets[ix(e)].into())] = true;
            }
        }
    }
    let keep = |v: u32| node(v) && touched[ix(v.into())];
    let id: Vec<u32> = (0..n)
        .scan(0, |next, v| {
            let at = *next;
            *next += u32::from(keep(v));
            Some(at)
        })
        .collect();
    let (mut o, mut t) = (vec![0], Vec::new());
    for v in (0..n).filter(|&v| keep(v)) {
        let range = offsets[ix(v.into())]..offsets[ix(v.into()) + 1];
        t.extend(
            range
                .filter(|&e| kept(v, e))
                .map(|e| id[ix(targets[ix(e)].into())]),
        );
        o.push(t.len() as u64);
    }
    let node_bits = bits(n.into(), &|v| node(u32::try_from(v).unwrap()));
    let entry_bits = entry.map(|f| bits(targets.len() as u64, f));
    ((o, t), node_bits, entry_bits)
}

/// Views over a raw and a compressed parent, as masks and materialized, against
/// the raw arrays of the same view: the same lists, offsets and drivers' results.
#[test]
fn views_hand_out_the_lists_they_define() {
    let n = 70;
    let (offsets, targets) = lists(n, None);
    let encoded = encode(&offsets, &targets).unwrap();
    let index = AdjacencyIndex::parse(&encoded.index).unwrap();
    let csr = Raw::new(&offsets, &targets).unwrap();
    let heap = Compressed::new(Adjacency::new(&index, &encoded.data).unwrap());
    let some = |v: u32| v % 7 != 3;
    let odd = |e: u64| e % 3 != 1;
    type Case<'a> = (&'a dyn Fn(u32) -> bool, Option<&'a dyn Fn(u64) -> bool>);
    let cases: [Case<'_>; 4] = [
        (&|_| true, None),
        (&some, None),
        (&|_| true, Some(&odd)),
        (&some, Some(&odd)),
    ];
    let memory = Memory::unlimited();
    for (k, (node, entry)) in cases.into_iter().enumerate() {
        let ((o, t), nodes, entries) = filtered(&offsets, &targets, node, entry);
        let expected = drive(&Raw::new(&o, &t).unwrap(), &o).unwrap();
        let clone = |b: &NodeArray<u64>| {
            NodeArray::try_from_fn(&memory, "test", b.len(), |i| b[i]).unwrap()
        };
        let copy = |e: &Option<NodeArray<u64>>| e.as_ref().map(clone);
        let settings = Settings::default();
        let first = Some(clone(&nodes));
        let raw = View::new(&csr, &memory, settings, first, copy(&entries)).unwrap();
        assert_eq!(drive_view(raw, &o, &t), expected, "case {k}, raw");
        let compressed = View::new(&heap, &memory, settings, Some(nodes), entries).unwrap();
        assert_eq!(
            drive_view(compressed, &o, &t),
            expected,
            "case {k}, compressed"
        );
    }
}

/// A frontier in any order, each node as often as it is in it, also with an empty list:
/// the drivers hand out the lists of `o`/`t` in that order, from every source built in
/// memory, from views of them, and from views of views. Kills a source that looks its
/// nodes up in increasing order, that leaves out an empty list, or that takes a node given
/// twice once.
#[test]
fn a_frontier_in_any_order_is_read_in_that_order() {
    fn check<S: Source>(source: &S, (o, t): &(Vec<u64>, Vec<u32>), name: &str) {
        let n = source.nodes();
        assert_eq!(ix(n.into()), o.len() - 1, "{name}");
        // Downwards in steps of 11, twice, with each third node again at once.
        let ids = (0..2 * n).flat_map(|i| {
            let v = (n - 1) - i * 11 % n;
            std::iter::repeat_n(v, if i % 3 == 0 { 2 } else { 1 })
        });
        let ids: Vec<u32> = ids.collect();
        let list = |v: u32| {
            (
                o[ix(v.into())],
                Vec::from(&t[ix(o[ix(v.into())])..ix(o[ix(v.into()) + 1])]),
            )
        };
        let expected: Vec<_> = ids.iter().map(|&v| (v, list(v))).collect();
        assert!(expected.iter().any(|(_, (_, l))| l.is_empty()), "{name}");
        let settings = Settings {
            batch_entries: 5,
            ..Settings::default()
        };
        EdgeMap::with(source, &Memory::unlimited(), settings, |plan| {
            let frontier: Vec<Node<'_>> = ids.iter().filter_map(|&v| plan.node(v)).collect();
            let seen = std::sync::Mutex::new(Vec::new());
            plan.frontier_serial_with(
                &frontier,
                || (),
                |(): &mut (), row, _| {
                    let list = row.list.iter().map(|u| u.get()).collect::<Vec<_>>();
                    let row = (row.node.get(), (row.first_entry, list));
                    seen.lock().unwrap().push(row);
                },
            )
            .unwrap();
            assert_eq!(seen.into_inner().unwrap(), expected, "{name}");
            let sum = |acc: &mut u64, row: Row<'_, '_>, _: &mut Worker<'_, '_, S, ()>| {
                *acc += row.list.len() as u64;
            };
            let entries: u64 = plan.frontier(&frontier, sum).unwrap();
            let expected: usize = expected.iter().map(|e| e.1.1.len()).sum();
            assert_eq!(entries, expected as u64, "{name}");
        });
    }
    /// The same through a view of `source`, and through a view of that one.
    fn check_views<S: Source>(source: &S, lists: &(Vec<u64>, Vec<u32>), name: &str) {
        check(source, lists, name);
        let memory = Memory::unlimited();
        let some = |v: u32| v % 7 != 3;
        let odd = |e: u64| e % 3 != 1;
        let entries: [Option<&dyn Fn(u64) -> bool>; 2] = [None, Some(&odd)];
        for (k, entry) in entries.into_iter().enumerate() {
            let settings = Settings::default();
            let (once, nodes, bits) = filtered(&lists.0, &lists.1, some, entry);
            let view = View::new(source, &memory, settings, Some(nodes), bits).unwrap();
            check(&view, &once, &format!("{name}, view {k}"));
            let (twice, nodes, bits) = filtered(&once.0, &once.1, some, entry);
            let above = View::new(&view, &memory, settings, Some(nodes), bits).unwrap();
            check(&above, &twice, &format!("{name}, view {k} of it"));
        }
    }
    let (offsets, targets) = lists(70, None);
    let encoded = encode(&offsets, &targets).unwrap();
    let index = AdjacencyIndex::parse(&encoded.index).unwrap();
    let data = unmapped(&encoded.data);
    let (raw, heap) = (
        Raw::new(&offsets, &targets).unwrap(),
        Compressed::new(Adjacency::new(&index, &encoded.data).unwrap()),
    );
    let streamed = Compressed::streamed(&index, &data, 0).unwrap();
    let all = (offsets.clone(), targets.clone());
    check_views(&raw, &all, "raw");
    check_views(&heap, &all, "encoded");
    check_views(&streamed, &all, "streamed");
}

/// The lists of `of`, but for [`lists`](Source::lists): it hands back what `lies` makes of
/// the nodes that it is given.
struct Lying<'a> {
    of: Raw<'a>,
    lies: fn(&[u32]) -> Vec<u32>,
}

impl source::sealed::Sealed for Lying<'_> {}

// SAFETY: every list is one of `of`, and so are the nodes and their number. `lists` breaks
// the contract on purpose, and only `a_parent_that_hands_back_other_nodes_is_refused` calls
// it, which reads no state by what it hands out.
unsafe impl Source for Lying<'_> {
    type Reader = ();

    fn nodes(&self) -> u32 {
        self.of.nodes()
    }

    fn entry_offset(&self, v: u32) -> u64 {
        self.of.entry_offset(v)
    }

    fn reader(&self, _: &Memory, _: usize, _: usize) -> Result<(), Error> {
        Ok(())
    }

    fn list_bytes(&self, _: u64, _: u64, _: usize) -> u64 {
        0
    }

    fn scan(
        &self,
        (): &mut (),
        nodes: Range<u32>,
        filter: impl Fn(u32) -> bool,
        f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error> {
        self.of.scan(&mut (), nodes, filter, f)
    }

    fn lists(
        &self,
        (): &mut (),
        nodes: &[u32],
        f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error> {
        self.of.lists(&mut (), &(self.lies)(nodes), f)
    }

    fn list<'r>(&'r self, (): &'r mut (), v: u32) -> Result<(u64, &'r [u32]), Error> {
        Ok(self.of.get(v))
    }
}

/// A view ends its read where its parent leaves out a node, hands one back twice, in
/// another order, also one with as many kept entries, or that was not asked for, also one
/// that is not in the view; and it hands out no list from there on.
#[test]
fn a_parent_that_hands_back_other_nodes_is_refused() {
    let (offsets, targets) = lists(70, None);
    // Without nodes 3, 10, 17 and so on of the parent. The view's ids of four of the others.
    let ((kept, _), bits, _) = filtered(&offsets, &targets, |v| v % 7 != 3, None);
    let asked: Vec<u32> = [24, 12, 11, 12].iter().map(|p| p - (p + 3) / 7).collect();
    // Two nodes that only their ids tell apart: each has as many kept entries.
    let mut nodes = (0..).zip(kept.windows(2)).map(|(v, w)| (w[1] - w[0], v));
    let (degree, one) = nodes.find(|of| of.0 > 0).unwrap();
    let alike = [one, nodes.find(|of| of.0 == degree).unwrap().1];
    type Lie = fn(&[u32]) -> Vec<u32>;
    let lies: [(&[u32], Lie, usize); 7] = [
        (&asked, |p| p.into(), 4),
        (&asked, |p| p[..3].into(), 3),
        (&asked, |p| [p[0], p[2], p[3]].into(), 1),
        (&asked, |p| [p[0], p[1], p[1], p[2], p[3]].into(), 2),
        (&asked, |p| [p[1], p[0], p[2], p[3]].into(), 0),
        // 10 is not kept, and has as many kept nodes before it as 11.
        (&asked, |p| [p[0], p[1], 10, p[3]].into(), 2),
        (&alike, |p| [p[1], p[0]].into(), 0),
    ];
    for (k, (asked, lies, handed)) in lies.into_iter().enumerate() {
        let of = Raw::new(&offsets, &targets).unwrap();
        let memory = Memory::unlimited();
        let bits = NodeArray::try_from_fn(&memory, "test", bits.len(), |i| bits[i]).unwrap();
        let parent = Lying { of, lies };
        let view = View::new(&parent, &memory, Settings::default(), Some(bits), None).unwrap();
        let mut reader = view.reader(&memory, 16, 4).unwrap();
        let mut seen = Vec::new();
        let result = view.lists(&mut reader, asked, |v, _, _| seen.push(v));
        assert_eq!(seen, asked[..handed], "lie {k}");
        assert_eq!(result.is_err(), k > 0, "lie {k}: {result:?}");
    }
}

/// The drivers' results on `view` as a mask, which must be those of the view
/// materialized and of the mask again after a release.
fn drive_view<S: Source>(mut view: View<'_, S>, o: &[u64], t: &[u32]) -> [u64; 5] {
    let n = u32::try_from(o.len() - 1).unwrap();
    assert_eq!((view.nodes(), Source::entries(&view)), (n, t.len() as u64));
    let mask = drive(&view, o).unwrap();
    within_list_bytes(&view);
    view.materialize(&Memory::unlimited()).unwrap();
    assert!(view.materialized_bytes() > 0);
    assert_eq!(drive(&view, o).unwrap(), mask);
    within_list_bytes(&view);
    view.release();
    assert_eq!(drive(&view, o).unwrap(), mask);
    let gathered = view.gather(&Memory::unlimited(), "test", |e| e).unwrap();
    assert_eq!(gathered.len(), t.len());
    mask
}

/// A fresh reader of `source` reserves no more than `list_bytes` beyond what it holds
/// when made, to hand out each list whole by `list` and from entry 0 by `list_part`.
fn within_list_bytes<S: Source>(source: &S) {
    const BATCH: usize = 16;
    for v in 0..source.nodes() {
        let d = source.degree(v);
        let budget = Arc::new(Budget::unlimited());
        let memory = Memory::new(budget.clone());
        let mut reader = source.reader(&memory, BATCH, 4).unwrap();
        let held = budget.used();
        assert_eq!(source.list(&mut reader, v).unwrap().1.len(), ix(d.into()));
        if d > 0 {
            let part = source
                .list_part(&mut reader, v, (0, 0), ix(d.into()))
                .unwrap();
            assert_eq!(part.len(), ix(d.into()));
        }
        let bound = source.list_bytes(d.into(), d.into(), BATCH);
        assert!(
            budget.peak() - held <= bound,
            "node {v}: {} > {bound}",
            budget.peak() - held
        );
    }
}

/// One corrupt list: the scan and the frontier that reach it fail and hand out no
/// list of it; a scan that skips its block, and a frontier without it, then succeed
/// with the same reader.
#[test]
fn a_corrupt_list_is_refused_and_the_reader_stays_usable() {
    let (n, bad) = (70, 40);
    let (offsets, targets) = lists(n, Some(bad));
    let encoded = encode(&offsets, &targets).unwrap();
    let index = AdjacencyIndex::parse(&encoded.index).unwrap();
    let heap = Compressed::new(Adjacency::new(&index, &encoded.data).unwrap());
    let data = unmapped(&encoded.data);
    let streamed = Compressed::streamed(&index, &data, 0).unwrap();
    check_corrupt(&heap, bad);
    check_corrupt(&streamed, bad);
}

fn check_corrupt<S: Source>(source: &S, bad: u32) {
    let memory = Memory::unlimited();
    EdgeMap::with(source, &memory, Settings::default(), |plan| {
        let values: Vec<u8> = (0..plan.nodes()).map(|_| 0).collect();
        let per = plan.per_node(&values).unwrap();
        fn sum<'g>(per: PerNode<'_, 'g, u8>, acc: &mut u64, row: Row<'_, 'g>) {
            *acc += row.list.iter().map(|&u| u64::from(per[u])).sum::<u64>();
        }
        let good: Vec<Node<'_>> = (0..10).filter_map(|v| plan.node(v)).collect();
        let with_bad: Vec<Node<'_>> = (bad - 2..bad + 2).filter_map(|v| plan.node(v)).collect();
        for _ in 0..2 {
            assert!(
                plan.frontier(&good, |a: &mut u64, r, _| sum(per, a, r))
                    .is_ok()
            );
            let e = plan
                .frontier(&with_bad, |a: &mut u64, r, _| sum(per, a, r))
                .unwrap_err();
            assert!(
                matches!(e, Error::Target { node, .. } if node == bad),
                "{e}"
            );
            let e = plan
                .scan((), all, |a: &mut u64, (), _, r, _| sum(per, a, r))
                .unwrap_err();
            assert!(
                matches!(e, Error::Target { node, .. } if node == bad),
                "{e}"
            );
            let far = |v: Node<'_>| v.get().abs_diff(bad) > 64;
            assert!(
                plan.scan((), far, |a: &mut u64, (), _, r, _| sum(per, a, r))
                    .is_ok()
            );
        }
    });
}

/// `n` nodes: each node of `hubs` lists `degree` nodes spread over the graph, every
/// other node `v` lists the `v % 5` nodes after it.
fn with_hubs(n: u32, hubs: &[u32], degree: u32) -> (Vec<u64>, Vec<u32>) {
    let (mut offsets, mut targets) = (vec![0], Vec::new());
    for v in 0..n {
        let mut list: Vec<u32> = if hubs.contains(&v) {
            (0..degree)
                .map(|k| (v + 1 + k * (n / degree)) % n)
                .collect()
        } else {
            (1..=v % 5).map(|k| (v + k) % n).collect()
        };
        list.sort_unstable();
        list.dedup();
        targets.extend(list);
        offsets.push(targets.len() as u64);
    }
    (offsets, targets)
}

/// The value of a part: a number that changes with each of its entries.
fn value(first: u64, part: &[u32]) -> u64 {
    part.iter()
        .fold(first.wrapping_mul(0x9E37_79B9_7F4A_7C15), |h, &t| {
            h.rotate_left(7) ^ u64::from(t)
        })
}

/// A sequence of values, by a polynomial hash: adding two is associative but not
/// commutative, so the sum shows the order the driver adds in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seq {
    hash: u64,
    pow: u64,
}

impl Seq {
    fn of(x: u64) -> Self {
        Self {
            hash: x,
            pow: 0x100_0000_01B3,
        }
    }
}

impl Reduce for Seq {
    const ZERO: Self = Self { hash: 0, pow: 1 };
    fn add(self, other: Self) -> Self {
        Self {
            hash: self.hash.wrapping_mul(other.pow).wrapping_add(other.hash),
            pow: self.pow.wrapping_mul(other.pow),
        }
    }
}

/// A frontier driver.
#[derive(Clone, Copy, Debug)]
enum Driver {
    /// `push_set`, over a set of the frontier's nodes.
    Parts,
    /// `frontier_with`.
    Whole,
    /// `frontier_set`, over a set of the frontier's nodes; it checks that the set ends
    /// empty.
    Set,
}

/// The sum of `driver` over `frontier` on `threads` threads.
fn pushed<S: Source>(source: &S, frontier: &[u32], threads: usize, driver: Driver) -> Seq {
    par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
        let memory = Memory::unlimited();
        EdgeMap::with(source, &memory, Settings::default(), |plan| {
            let f: Vec<Node<'_>> = frontier.iter().filter_map(|&v| plan.node(v)).collect();
            let body = |acc: &mut Seq, row: Row<'_, '_>, _: &mut Worker<'_, '_, S, ()>| {
                *acc = acc.add(Seq::of(value(row.first_entry, ids(row.list))));
            };
            match driver {
                Driver::Whole => plan.frontier_with(&f, || (), body),
                Driver::Parts | Driver::Set => {
                    let mut set = plan.node_set(&memory).unwrap();
                    f.iter().for_each(|&v| _ = set.insert(v));
                    let most = f.len() as u64;
                    let sum = if matches!(driver, Driver::Parts) {
                        plan.push_set(&mut set, most, || (), body)
                    } else {
                        plan.frontier_set(&mut set, most, |acc, row, w| body(acc, row, w))
                    };
                    assert!(f.iter().all(|&v| !set.contains(v)), "the set ends empty");
                    assert!(set.is_empty(), "no mark is left");
                    sum
                }
            }
            .unwrap()
        })
    })
    .unwrap()
}

/// The values of `frontier_with` add in frontier order, also in a group of more than
/// one run, whatever the threads and the source; so do those of `frontier_set` over a
/// set of the same nodes: in many tasks, in one task of a set of more nodes than words a
/// task (a dense run of 24 words, cut by a walk), and in one task of few nodes.
#[test]
#[cfg_attr(
    miri,
    ignore = "the drivers' unsafe code is reached by the tests above"
)]
fn frontier_adds_runs_in_order() {
    let n = 70_000;
    // Lists of 20,000 entries side by side: their group is cut into several runs.
    let (offsets, targets) = with_hubs(n, &[3, 4, 5, 6, 8, 30_000], 20_000);
    let encoded = encode(&offsets, &targets).unwrap();
    let index = AdjacencyIndex::parse(&encoded.index).unwrap();
    let list = |v: usize| &targets[ix(offsets[v])..ix(offsets[v + 1])];
    let csr = Raw::new(&offsets, &targets).unwrap();
    let heap = Compressed::new(Adjacency::new(&index, &encoded.data).unwrap());
    let many: Vec<u32> = (0..n).filter(|v| v % 3 != 1).collect();
    let run: Vec<u32> = (6400..6400 + 24 * 64).collect();
    let few: Vec<u32> = many.iter().copied().filter(|v| v % 9_000 == 0).collect();
    for (name, frontier) in [("many", &many), ("run", &run), ("few", &few)] {
        let want = frontier.iter().fold(Seq::ZERO, |sum, &v| {
            let v = ix(v.into());
            sum.add(Seq::of(value(offsets[v], list(v))))
        });
        for threads in [1, 3, 8] {
            for driver in [Driver::Whole, Driver::Set] {
                let case = format!("{name}, {threads}, {driver:?}");
                assert_eq!(pushed(&csr, frontier, threads, driver), want, "csr, {case}");
                assert_eq!(
                    pushed(&heap, frontier, threads, driver),
                    want,
                    "compressed, {case}"
                );
            }
        }
    }
}

/// A body's error stops `frontier_set`, and the set still ends empty.
#[test]
fn frontier_set_ends_empty_after_an_error() {
    let (offsets, targets) = lists(5000, None);
    let csr = Raw::new(&offsets, &targets).unwrap();
    let memory = Memory::unlimited();
    EdgeMap::with(&csr, &memory, Settings::default(), |plan| {
        let mut set = plan.node_set(&memory).unwrap();
        for v in (0..plan.nodes()).filter_map(|v| plan.node(v)).step_by(2) {
            set.insert(v);
        }
        let got = plan.frontier_set(&mut set, 2500, |_: &mut u64, row, _| {
            if row.node.get() == 2222 {
                ControlFlow::Break(Error::Invalid("stop"))
            } else {
                ControlFlow::Continue(())
            }
        });
        assert!(matches!(got, Err(Error::Invalid("stop"))), "{got:?}");
        assert!(
            (0..plan.nodes())
                .filter_map(|v| plan.node(v))
                .all(|v| !set.contains(v)),
            "the set ends empty"
        );
    });
}

/// The values of `push_set` add in node order, the long lists last and their parts in
/// order, whatever the threads and the source.
#[test]
#[cfg_attr(
    miri,
    ignore = "the drivers' unsafe code is reached by the tests above"
)]
fn push_set_adds_parts_in_order() {
    let n = 6000;
    // 41 lists of 2,500 entries: more than one wave of 2^16 entries.
    let hubs: Vec<u32> = (0..41).map(|i| 99 * i + 3).collect();
    let (offsets, targets) = with_hubs(n, &hubs, 2500);
    let encoded = encode(&offsets, &targets).unwrap();
    let index = AdjacencyIndex::parse(&encoded.index).unwrap();
    let list = |v: usize| &targets[ix(offsets[v])..ix(offsets[v + 1])];
    let frontier: Vec<u32> = (0..n).filter(|v| v % 3 != 1).collect();
    let long = |v: &u32| list(ix((*v).into())).len() > PART_ENTRIES;
    let (hubs, short): (Vec<u32>, Vec<u32>) = frontier.iter().partition(|v| long(v));
    let mut want = Seq::ZERO;
    for &v in short.iter().chain(&hubs) {
        let v = ix(v.into());
        for (k, part) in list(v).chunks(PART_ENTRIES).enumerate() {
            want = want.add(Seq::of(value(offsets[v] + (k * PART_ENTRIES) as u64, part)));
        }
        if list(v).is_empty() {
            want = want.add(Seq::of(value(offsets[v], &[])));
        }
    }
    let csr = Raw::new(&offsets, &targets).unwrap();
    let heap = Compressed::new(Adjacency::new(&index, &encoded.data).unwrap());
    for threads in [1, 3, 8] {
        assert_eq!(
            pushed(&csr, &frontier, threads, Driver::Parts),
            want,
            "csr, {threads}"
        );
        assert_eq!(
            pushed(&heap, &frontier, threads, Driver::Parts),
            want,
            "compressed, {threads}"
        );
    }
}

/// `push_set` holds no more reader slots than there are workers: its peak stays within
/// the set, a slot (two readers, each with its usual batch and a buffer of the longest
/// list) per thread, the list of the long lists and the copies of one wave of them, the
/// results of the runs, and the set's tasks, which stay within `set_tasks_bytes`.
#[test]
#[cfg_attr(
    miri,
    ignore = "the drivers' unsafe code is reached by the tests above"
)]
fn push_set_holds_a_reader_slot_per_worker() {
    use everygraph_core::Budget;
    use everygraph_format::adjacency::Batch;
    use std::sync::Arc;
    let (n, degree) = (40_000_u32, 20_000);
    let hubs: Vec<u32> = (0..64).map(|i| i * 600 + 3).collect();
    let (offsets, targets) = with_hubs(n, &hubs, degree);
    let encoded = encode(&offsets, &targets).unwrap();
    let index = AdjacencyIndex::parse(&encoded.index).unwrap();
    let heap = Compressed::new(Adjacency::new(&index, &encoded.data).unwrap());
    let frontier: Vec<u32> = (0..n).filter(|v| v % 2 == 1 || hubs.contains(v)).collect();
    for threads in [1, 8] {
        let budget = Arc::new(Budget::unlimited());
        let memory = Memory::from(budget.clone());
        let peak = par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
            EdgeMap::with(&heap, &memory, Settings::default(), |plan| {
                let mut set = plan.node_set(&memory).unwrap();
                for v in frontier.iter().filter_map(|&v| plan.node(v)) {
                    set.insert(v);
                }
                let hub = plan.node(hubs[5]).unwrap();
                plan.push_set(
                    &mut set,
                    frontier.len() as u64,
                    || (),
                    |acc: &mut u64, row, w| {
                        *acc += w.lists.get(hub).unwrap().list.len() as u64 + row.list.len() as u64;
                    },
                )
                .unwrap();
                budget.peak()
            })
        })
        .unwrap();
        let lists = FRONTIER_GRAIN.max(ix(block_nodes(n).into()));
        let longest = ix(degree.into()) + 3;
        let reader = Batch::bytes_for(8192 + 3, lists) + Batch::bytes_for(longest, lists);
        let copies = longest.max(WAVE) * size_of::<Node<'_>>();
        // At most a run per node of the frontier, and a part per 1,024 entries of a hub.
        let runs = frontier.len();
        let parts = hubs.len() * ix(degree.into()).div_ceil(PART_ENTRIES);
        let results = runs * (size_of::<Option<(u64, Traversed)>>() + size_of::<Range<usize>>())
            + frontier.len().div_ceil(FRONTIER_GRAIN) * size_of::<Vec<Range<usize>>>()
            + parts * size_of::<Option<(u64, Traversed)>>();
        let held = |purpose: &str| -> u64 {
            let report = budget.report();
            let used = report.purposes.iter().filter(|u| u.purpose == purpose);
            used.map(|u| u.peak).sum()
        };
        let tasks = set_tasks_bytes::<u64>(n, 1);
        let (set, held_tasks) = (held("node set"), held("node set tasks"));
        assert!(
            0 < held_tasks && held_tasks <= tasks,
            "{threads} threads: tasks {held_tasks}, bound {tasks}"
        );
        let bound = (threads * 2 * reader + copies + 4 * hubs.len() + results) as u64 + set + tasks;
        assert!(
            peak <= bound,
            "{threads} threads: peak {peak}, bound {bound}"
        );
    }
}
