// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Every way to read the lists gives the lists that were encoded, with every decoder.

use std::ops::Range;

use everygraph_core::{Budget, Memory, MemoryKind, NodeId, Reservation};
use everygraph_format::adjacency::{
    Adjacency, BATCH_NODES, Batch, DecodeError, FormatError, List, ListError, SLACK,
};
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::{ix, to_usize};
use proptest::prelude::*;

use super::support::{MIRI, config, csr};
use super::{Lists, arb_lists, corpus, decoded, encoded, id, node, rising, unlimited};

/// Every way to read `lists`, encoded.
fn check(lists: &Lists) {
    let (offsets, targets) = csr(lists);
    let e = encoded(lists);
    let n = lists.len();
    let index = &e.index;
    assert_eq!(
        (ix(index.nodes()), index.entries()),
        (n, targets.len() as u64)
    );
    for (v, &offset) in offsets.iter().enumerate() {
        assert_eq!(index.entry_offset(id(v)).get(), offset);
    }
    for (v, list) in lists.iter().enumerate() {
        assert_eq!(ix(index.degree(id(v))), list.len());
    }
    let step = (n / if MIRI { 4 } else { 64 }).max(1);
    for start in (0..=n).step_by(step) {
        for end in [n, (start + 5).min(n)] {
            let got: Vec<_> = index.degrees(node(start)..node(end)).map(ix).collect();
            let want: Vec<_> = lists[start..end].iter().map(Vec::len).collect();
            assert_eq!(got, want, "degrees {start}..{end}");
        }
    }
    for adjacency in decoded(&e) {
        singly(adjacency, lists, &offsets);
        parts(adjacency, lists);
        let ends = [0, 1, 47, 48, 49, n / 2, n.saturating_sub(1), n];
        let ends = if MIRI { &ends[2..4] } else { &ends };
        for &start in ends.iter().filter(|&&start| start <= n) {
            for &end in ends.iter().chain(&[start + 1, start + 3, n]) {
                if start <= end && end <= n {
                    range(adjacency, lists, &e.data, start..end);
                }
            }
        }
        let (mut o, mut t) = (vec![u64::MAX; n + 1], vec![0; targets.len()]);
        adjacency.decode_all(&mut o, &mut t).unwrap();
        assert_eq!((o, t), (offsets.clone(), targets.clone()), "decode_all");
    }
}

/// Each list alone, whole and its first entries.
fn singly(adjacency: Adjacency<'_>, lists: &Lists, offsets: &[u64]) {
    let name = adjacency.decoder().name();
    let ((mut buf, mut held), mut batch) = (unlimited(), Batch::default());
    let prefixes: &[usize] = if MIRI {
        &[0, 5]
    } else {
        &[0, 1, 3, 4, 5, 8, 9, 15, 16]
    };
    for (v, list) in lists.iter().enumerate() {
        let got = adjacency.neighbors(id(v), &mut buf, &mut held).unwrap();
        assert_eq!(got, list, "{name} node {v}");
        for &k in prefixes.iter().chain(&[list.len() + 1]) {
            let got = adjacency
                .neighbors_prefix(id(v), k, &mut buf, &mut held)
                .unwrap();
            assert_eq!(
                got,
                &list[..k.min(list.len())],
                "{name} node {v} prefix {k}"
            );
        }
        let got = adjacency.decode_list(id(v), &mut batch).unwrap();
        assert_eq!(got, of(v, offsets[v], list, list), "{name}");
    }
}

/// What a batch says of the list of node `v`, whose entries `targets` it holds.
fn of<'a>(v: usize, entry: u64, list: &[u32], targets: &'a [u32]) -> List<'a> {
    List {
        node: id(v),
        entry,
        degree: list.len(),
        targets,
    }
}

/// Parts of a list, from a multiple of four to anywhere after it.
fn parts(adjacency: Adjacency<'_>, lists: &Lists) {
    let mut batch = Batch::default();
    for (v, list) in lists.iter().enumerate() {
        let d = list.len();
        for from in (4..d).step_by(4).take(if MIRI { 1 } else { 5 }) {
            for to in [from + 1, from + 4, from + 5, from + 13, d] {
                let part = from..to.min(d);
                let got = adjacency
                    .decode_part(id(v), (from, list[from - 1]), part.end, &mut batch)
                    .unwrap();
                assert_eq!(got, &list[part], "node {v}");
            }
        }
    }
}

/// The lists of `nodes` in batches, some of them in batches, all at once, and from the bytes of
/// a window alone.
fn range(adjacency: Adjacency<'_>, lists: &Lists, data: &[u8], nodes: Range<usize>) {
    let (index, name) = (adjacency.index(), adjacency.decoder().name());
    let (offsets, targets) = csr(&lists[nodes.clone()]);
    let base = index.entry_offset(id(nodes.start)).get();
    let ends: Vec<u64> = offsets[1..].iter().map(|o| o + base).collect();
    let ids = node(nodes.start)..node(nodes.end);
    let mut batch = Batch::default();
    let budgets: &[usize] = if MIRI {
        &[5]
    } else {
        // The least first: a batch that is large already hides one that is sized too small.
        &[0, 1, 5, 64, usize::MAX]
    };
    for &budget in budgets {
        let mut at = nodes.start;
        while at < nodes.end {
            // Sized first, the decode does not allocate.
            let entries = adjacency.room_for(node(at), usize::MAX, budget);
            batch.reserve(entries, nodes.end - at);
            let held = batch.heap_bytes();
            let next = ix(adjacency
                .decode_nodes(node(at)..ids.end, budget, &mut batch)
                .unwrap());
            assert_eq!(batch.heap_bytes(), held, "{name} a batch of {nodes:?} grew");
            assert_eq!(next, at + batch.len());
            assert!(batch.len() == 1 || batch.targets().len() <= budget);
            // It ends where the next list does not fit.
            let taken = batch.targets().len();
            assert!(next == nodes.end || taken + lists[next].len() > budget);
            for (got, v) in batch.iter().zip(at..) {
                let entry = index.entry_offset(id(v)).get();
                assert_eq!(got, of(v, entry, &lists[v], &lists[v]), "{name} {nodes:?}");
            }
            assert!(next > at, "{name}: no progress at {at}");
            at = next;
        }
    }
    let some: Vec<_> = ids.clone().rev().filter(|v| v % 3 != 1).collect();
    picked(adjacency, lists, &some);
    let (mut e, mut t) = (vec![0; nodes.len()], vec![0; targets.len()]);
    adjacency.decode_lists(ids.clone(), &mut e, &mut t).unwrap();
    assert_eq!((&e, &t), (&ends, &targets), "{name} decode_lists {nodes:?}");
    window(adjacency, lists, data, ids);
}

/// The lists of `some` picked, whole and their first entries.
fn picked(adjacency: Adjacency<'_>, lists: &Lists, some: &[u32]) {
    let mut batch = Batch::default();
    let cases: &[(usize, usize)] = if MIRI {
        &[(3, 5)]
    } else {
        &[(1, usize::MAX), (3, 5), (16, 0), (17, 64), (usize::MAX, 30)]
    };
    for &(prefix, budget) in cases {
        let mut seen = Vec::new();
        while seen.len() < some.len() {
            let taken = adjacency
                .decode_picked(&some[seen.len()..], prefix, budget, &mut batch)
                .unwrap();
            assert!(taken > 0 && taken == batch.len());
            assert!(taken == 1 || batch.targets().len() <= budget);
            for (i, (got, &v)) in batch.iter().zip(&some[seen.len()..]).enumerate() {
                let list = &lists[ix(v)];
                // A short list comes whole.
                let len = if list.len() < 16 {
                    list.len()
                } else {
                    prefix.min(list.len())
                };
                let entry = adjacency.index().entry_offset(NodeId::new(v)).get();
                assert_eq!(got, of(ix(v), entry, list, &list[..len]));
                assert_eq!(got, batch.list(i));
            }
            seen.extend(batch.iter().map(|list| list.node.get()));
        }
        assert_eq!(seen, some);
    }
}

/// The lists of `nodes` from the bytes that `data_ranges` names, with a byte more and without
/// the last one.
fn window(adjacency: Adjacency<'_>, lists: &Lists, whole: &[u8], nodes: Range<u32>) {
    let index = adjacency.index();
    let ranges = index
        .data_ranges(nodes.clone())
        .map(|r| to_usize(r.start)..to_usize(r.end));
    // Only these bytes are the lists': the others are 0xff, which no list survives.
    let mut data = vec![0xff; whole.len()];
    for r in &ranges {
        data[r.clone()].copy_from_slice(&whole[r.clone()]);
    }
    assert!(
        ranges[1].is_empty() || ranges[0].end < ranges[1].start,
        "{ranges:?}"
    );
    let of = |more: usize| {
        let slice = |r: &Range<usize>| {
            let end = if r.is_empty() {
                r.end
            } else {
                (r.end + more).min(data.len())
            };
            &data[r.start..end]
        };
        [slice(&ranges[0]), slice(&ranges[1])]
    };
    let mut batch = Batch::default();
    for more in [0, 1] {
        let window = Adjacency::window(index, nodes.clone(), of(more))
            .unwrap()
            .with_decoder(adjacency.decoder());
        assert_eq!(window.nodes(), nodes);
        let end = window
            .decode_nodes(nodes.clone(), usize::MAX, &mut batch)
            .unwrap();
        assert_eq!(end, nodes.end);
        for list in batch.iter() {
            let v = list.node;
            assert_eq!(list.targets, lists[v.index()], "window {nodes:?} node {v}");
        }
        for v in nodes.clone() {
            let got = window.decode_list(NodeId::new(v), &mut batch).unwrap();
            assert_eq!(got.targets, lists[ix(v)], "window {nodes:?} node {v}");
        }
    }
    for (r, range) in ranges.iter().enumerate().filter(|(_, r)| !r.is_empty()) {
        let mut short = of(0);
        short[r] = &short[r][1..];
        let (expected, actual) = (range.len() as u64, range.len() as u64 - 1);
        assert_eq!(
            Adjacency::window(index, nodes.clone(), short).err(),
            Some(FormatError::Length { expected, actual })
        );
    }
}

/// The example of § 3 of the specification, byte for byte.
#[test]
fn the_example_of_the_specification() {
    let lists = vec![
        vec![1, 2],
        vec![],
        vec![0, 300],
        rising(16, 10, 1),
        vec![4],
        vec![70_000],
        vec![u32::MAX],
    ];
    let e = encoded(&lists);
    let mut data = vec![0, 0, 0, 0, 0x0e];
    data.extend([0; 15]);
    data.extend([
        1, 2, 0xfe, 0xff, 0x2a, 1, 0, 0x6b, 0x11, 1, 0xf9, 0xff, 0xff, 0xff,
    ]);
    assert_eq!(e.data, data);
    let mut index = b"EGADJIDX".to_vec();
    index.extend([2, 0, 0, 0, 0, 0, 0, 0]);
    for word in [7_u64, 23, 34, 1, 0, 0, 0x14, 0] {
        index.extend(word.to_le_bytes());
    }
    index.extend([8, 0, 9, 0x80, 4, 6, 7]);
    index.extend([0; 41]);
    index.extend([0x22, 0, 0, 0, 0, 0, 1, 0, 0x17, 0, 0, 0, 0, 0, 0, 0]);
    index.extend([0; 48]);
    index.extend([0x10, 0, 0x14, 0]);
    assert_eq!(e.index.as_bytes(), index);
    assert_eq!(e.index.entry_offset(id(5)).get(), 21);
    check(&lists);
}

/// Every degree on both sides of a group of four and of the end of the short lists, in graphs
/// that end around the end of a line.
#[test]
fn lists_around_the_ends_of_a_line() {
    let degrees = [0, 1, 4, 5, 8, 9, 15, 16, 17];
    let nodes = [0, 1, 47, 48, 49, 95, 96, 97];
    for &n in if MIRI { &nodes[4..5] } else { &nodes } {
        for shift in 0..if MIRI { 1 } else { degrees.len() } {
            let list = |v: usize| rising(degrees[(v + shift) % degrees.len()], node(v), 3);
            check(&(0..n).map(list).collect());
        }
    }
    // A line of long lists alone, one of empty lists alone, and one of short lists alone.
    for d in [0, 15, 16] {
        check(
            &(0..if MIRI { 50 } else { 100 })
                .map(|v| rising(d, v, 200))
                .collect(),
        );
    }
}

/// Differences on both sides of the ends of 1, 2, 3 and 4 bytes, first and last in the list, and
/// targets at both ends of the ids.
#[test]
fn differences_on_both_sides_of_each_width() {
    // Far enough from node 0 for a difference of -2^15.
    let first: u32 = if MIRI { 140 } else { 33_000 };
    let mut lists = vec![Vec::new(); ix(first)];
    for bits in [7, 15, 23, 31] {
        for off in [-1, 0, 1] {
            for far in [(1_i64 << bits) + off, off - (1 << bits)] {
                let near = |v: usize| u32::try_from(i64::from(node(v)) + far).ok();
                if near(lists.len()).is_some() {
                    lists.extend(near(lists.len()).map(|x| vec![x]));
                    let v = lists.len();
                    lists.extend(near(v).map(|x| vec![node(v).min(x), node(v).max(x)]));
                    // A long list too, whose first word is the zigzag of the difference.
                    lists.extend(near(lists.len()).map(|x| rising(16, x, 1)));
                }
            }
        }
    }
    lists.push(vec![0, u32::MAX]);
    lists.push(vec![u32::MAX]);
    lists.push(vec![0]);
    lists.push(rising(15, 0, 1 << 28));
    lists.push(rising(32, 0, 1 << 27));
    check(&lists);
}

/// The items of a line are wide from 65,536 entries of its long lists on, and from 65,536 bytes
/// of their records.
#[test]
#[cfg_attr(miri, ignore = "lists of 2^16 entries")]
fn a_line_with_long_lists_around_the_wide_items() {
    // 1 byte an entry and a quarter: 52,428 entries take 65,535 bytes.
    for d in [52_427, 52_428, 52_429, 65_535, 65_536] {
        for after in [0, 1] {
            let mut lists: Lists = vec![vec![1], rising(d, 0, 1), vec![], vec![2, 9]];
            lists.extend(vec![rising(16, 5, 1); after]);
            let e = encoded(&lists);
            let units = (e.index.as_bytes().len() - 3 * 64) / 4;
            let wide = d >= 52_429 || after == 1 && d >= 52_428 - 20;
            assert_eq!(
                units,
                if wide { 4 } else { 1 } * (1 + after),
                "{d} and {after}"
            );
            check(&lists);
        }
    }
}

#[test]
fn the_oracle_corpus_reads_back() {
    corpus(check);
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn arbitrary_lists_read_back(lists in arb_lists()) {
        check(&lists);
    }
}

/// A batch closes before the list that would take it past the entries asked for, or at 2^16
/// nodes; the first list is in it whatever its length.
#[test]
fn where_a_batch_ends() {
    let n = if MIRI { 100 } else { ix(BATCH_NODES) + 60 };
    let long: usize = if MIRI { 50 } else { 70_000 };
    let mut lists = vec![Vec::new(); n];
    lists[1] = rising(node(long), 0, 1);
    lists[3] = vec![1, 2];
    lists[n - 1] = vec![7];
    let e = encoded(&lists);
    let end =
        |from: usize, entries: usize| ix(e.index.batch_end(node(from)..node(n), entries as u64));
    assert_eq!(end(0, 5), 1);
    assert_eq!(end(0, long + 1), 3);
    assert_eq!(end(0, long + 2), if MIRI { n - 1 } else { 1 << 16 });
    assert_eq!(end(1, 0), 2);
    assert_eq!(end(2, 1), 3);
    assert_eq!(end(2, 2), if MIRI { n - 1 } else { (1 << 16) + 2 });
    assert_eq!((end(n - 1, 0), end(n, 0)), (n, n));
    assert_eq!(e.index.batch_end(2..4, u64::MAX), 4);
    // Lists picked, of two entries and one: a batch that they fill has both.
    let adjacency = Adjacency::new(&e.index, &e.data).unwrap();
    for (entries, lists) in [(0, 1), (2, 1), (3, 2)] {
        let mut batch = Batch::default();
        let picked = adjacency.decode_picked(&[3, node(n - 1)], usize::MAX, entries, &mut batch);
        assert_eq!((picked, batch.len()), (Ok(lists), lists));
    }
}

/// Lists here and there of an adjacency that does not fit in a cache, whose bytes are read ahead,
/// are those of the nodes asked for: nodes far apart, near, falling, twice, and some of each in a
/// row; with a corrupt one among them, its node is named.
#[test]
#[cfg_attr(miri, ignore = "an adjacency longer than a cache, read by safe code")]
fn lists_here_and_there_of_a_large_adjacency() {
    let mut rng = SplitMix64::new(1049);
    let mut below = |n: u32| u32::try_from(rng.next_u64() % u64::from(n)).unwrap();
    let n = 100_000;
    let lists: Lists = (0..n)
        .map(|v| rising(below(if v % 50 == 0 { 90 } else { 16 }), v, 1 + below(900)))
        .collect();
    let mut e = encoded(&lists);
    assert!(e.data.len() > 1 << 20);
    let mut some: Vec<u32> = (0..999).map(|_| below(n)).collect();
    some.extend((0..40).map(|i| 70_000 + 3 * i));
    some.extend((0..40).map(|i| 60_000 - 3 * i));
    some.extend((0..40).map(|i| 50_000 * (i % 2) + i / 5));
    for adjacency in decoded(&e) {
        for from in [0, 3, 999] {
            picked(adjacency, &lists, &some[from..]);
        }
    }
    // An entry twice, in the tenth list of a group.
    let bad = (some[32 + 9]..).find(|&v| lists[ix(v)].len() == 7).unwrap();
    some[32 + 9] = bad;
    let bytes = e.index.data_ranges(bad..bad + 1)[0].clone();
    let (at, width) = (to_usize(bytes.start), to_usize(bytes.end - bytes.start) / 7);
    e.data.copy_within(at..at + width, at + width);
    for adjacency in decoded(&e) {
        let mut batch = Batch::default();
        let got = adjacency.decode_picked(&some, usize::MAX, usize::MAX, &mut batch);
        let end = bad + 1;
        assert_eq!(got, Err(DecodeError::Corrupt { first: bad, end }));
        assert!(batch.is_empty());
        let before = adjacency.decode_picked(&some[..41], usize::MAX, usize::MAX, &mut batch);
        assert_eq!(before, Ok(41));
    }
}

/// A batch frees what it held beyond what it is shrunk to.
#[test]
fn a_batch_frees_what_it_is_shrunk_from() {
    let lists = vec![vec![1, 2], vec![0, 2, 3], vec![0, 1, 2, 3]];
    let e = encoded(&lists);
    let adjacency = Adjacency::new(&e.index, &e.data).unwrap();
    let mut batch = Batch::default();
    assert!(batch.is_empty());
    assert_eq!(adjacency.decode_nodes(0..3, 5, &mut batch), Ok(2));
    batch.reserve(1000, 100);
    let (entries, held) = (batch.capacity(), batch.heap_bytes());
    assert_eq!(entries, (1000, 100));
    assert_eq!(held as u64, Batch::bytes_for(1000, 100));
    batch.shrink_to(5, 2);
    assert!(batch.is_empty() && batch.heap_bytes() < held);
    let (entries, held) = batch.capacity();
    assert!(
        entries < 1000 && held < 100,
        "{entries} entries, {held} lists"
    );
}

/// A list whose buffer the budget cannot hold is refused before it is allocated, with nothing
/// left reserved; with the budget it needs, the reservation holds the buffer.
#[test]
fn a_list_larger_than_the_budget_is_refused() {
    let d = 10_000;
    let e = encoded(&[rising(d, 0, 1), vec![]]);
    let adjacency = Adjacency::new(&e.index, &e.data).unwrap();
    let whole = (ix(d) + SLACK) as u64 * 4;
    for (limit, fits) in [(whole - 1, false), (whole, true)] {
        let budget = std::sync::Arc::new(Budget::new(limit));
        let memory = Memory::new(budget.clone());
        let mut held = Reservation::empty(&memory, "list", MemoryKind::Anonymous);
        let mut buf = Vec::new();
        let half = adjacency
            .neighbors_prefix(id(0), 5000, &mut buf, &mut held)
            .unwrap();
        assert_eq!(half.len(), 5000);
        match adjacency.neighbors(id(0), &mut buf, &mut held) {
            Ok(list) => assert!(fits && list.len() == ix(d)),
            Err(e) => {
                assert!(!fits && matches!(e, ListError::Budget(_)), "{e}");
                assert_eq!((held.bytes(), buf.capacity()), (0, 0));
            }
        }
        assert_eq!(
            (budget.used(), held.bytes()),
            (held.bytes(), buf.capacity() as u64 * 4)
        );
        drop(held);
        assert_eq!(budget.used(), 0);
    }
}

/// A read that stops before the end of a damaged record refuses it as soon as it passes that end,
/// whatever follows the record.
#[test]
fn a_read_that_stops_early_stays_in_its_record() {
    // 16 entries in 20 bytes. With 4 bytes for each of the first four, the record ends after
    // them; with 4 for the next three, after seven.
    for (group, control, whole) in [(0, 0xff, 4), (1, 0x3f, 7)] {
        let mut e = encoded(&vec![rising(16, 0, 1); 2]);
        e.data[group] = control;
        for adjacency in decoded(&e) {
            let alone = Adjacency::window(&e.index, 0..1, [&e.data[..20], &[]]).unwrap();
            for adjacency in [adjacency, alone.with_decoder(adjacency.decoder())] {
                let ((mut buf, mut held), mut batch) = (unlimited(), Batch::default());
                for k in 1..16 {
                    let list = adjacency.neighbors_prefix(id(0), k, &mut buf, &mut held);
                    assert_eq!(list.is_ok(), k <= whole, "{k} entries");
                    let picked = adjacency.decode_picked(&[0], k, 99, &mut batch);
                    assert_eq!(picked.is_ok(), k <= whole, "{k} entries");
                    if k > 4 {
                        let part = adjacency.decode_part(id(0), (4, 3), k, &mut batch);
                        assert_eq!(part.is_ok(), k <= whole, "entries 4..{k}");
                    }
                }
            }
        }
    }
}

/// The error of a list, of a batch and of the whole names the first node whose list is corrupt.
#[test]
fn a_corrupt_list_is_refused_by_name_in_every_way() {
    let lists: Lists = (0..100).map(|v| rising(v % 20, v, 2)).collect();
    // Node 53 has 13 entries of a byte, and node 76 a record of 16 entries.
    for v in [53, 76] {
        let mut e = encoded(&lists);
        let [records, shorts] = e.index.data_ranges(v..v + 1);
        assert_eq!(shorts, 0..0, "one list is one run");
        let at = to_usize(records.start);
        // An entry again; a control byte that takes more bytes than the record has.
        e.data[at] = if v == 53 { e.data[at + 1] } else { 1 };
        let bad = || DecodeError::Corrupt {
            first: v,
            end: v + 1,
        };
        for adjacency in decoded(&e) {
            let ((mut buf, mut held), mut batch) = (unlimited(), Batch::default());
            let v = NodeId::new(v);
            let alone = adjacency.neighbors(v, &mut buf, &mut held);
            assert_eq!(alone, Err(ListError::Decode(bad())));
            assert_eq!(adjacency.decode_list(v, &mut batch), Err(bad()));
            assert!(batch.is_empty());
            assert_eq!(
                adjacency.decode_nodes(2..100, usize::MAX, &mut batch),
                Err(bad())
            );
            assert!(batch.is_empty());
            let some = [50, v.get(), 7];
            let picked = adjacency.decode_picked(&some, usize::MAX, usize::MAX, &mut batch);
            assert_eq!(picked, Err(bad()));
            assert!(batch.is_empty());
            assert_eq!(
                adjacency.decode_nodes(v.get() + 1..100, usize::MAX, &mut batch),
                Ok(100)
            );
            let (mut offsets, mut targets) = (vec![0; 101], vec![0; ix(950)]);
            assert_eq!(adjacency.decode_all(&mut offsets, &mut targets), Err(bad()));
            let part = adjacency.decode_part(v, (4, 0), 13, &mut batch);
            assert_eq!(part.is_err(), v.get() == 53);
        }
    }
}
