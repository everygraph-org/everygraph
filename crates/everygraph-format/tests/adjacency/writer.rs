// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The writer gives the same bytes however the lists come to it: from memory, one by one, in
//! parts cut anywhere, or as the union of two adjacencies.

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemoryError, Rounding, par};
use everygraph_format::adjacency::{
    Adjacency, Batch, DegreeProfile, EncodeError, Encoded, ListWriter, Output, encode,
    encoder_bytes, index_bytes_bound, list_bytes, list_bytes_bound, merge, merge_bytes_bound,
    union_degrees, union_growth,
};
use everygraph_oracle::{ix, to_usize};
use proptest::prelude::*;

use super::support::{MIRI, config};
use super::{Lists, arb_lists, encoded, node, rising};

/// The lists that make each kind of line: with items wide and narrow, of long lists alone, of
/// short ones alone, empty, and mixed.
fn every_line() -> Lists {
    let wide = if MIRI { 40 } else { 30_000 };
    let mut lists: Lists = (0..400_u32)
        .map(|v| match v / 48 {
            0 => rising(v % 19, v, 1 + v * v),
            1 => vec![],
            2 => rising(v % 16, v / 2, 300),
            3 => rising(16 + v % 5, v, 3),
            _ => rising(v * 7 % 23, v % 11, v),
        })
        .collect();
    lists[200] = rising(wide, 0, 1);
    lists[203] = rising(wide, 5, 300);
    lists[205] = rising(2 * wide, 5, 1);
    lists
}

/// A writer of some of the lists, and what it gave.
type Part = (ListWriter, Vec<u8>);

/// `part` with the lists of `next`, the part after it.
fn joined((mut part, mut data): Part, (next, bytes): Part) -> Part {
    let put = |b: &[u8]| {
        data.put(b);
        Ok::<_, EncodeError>(())
    };
    part.append(next, &bytes, put).unwrap();
    assert_eq!(part.data_bytes(), data.len() as u64);
    (part, data)
}

/// The bytes and the index of `lists`, written in parts that start at 0 and at `cuts`. Of the
/// parts left, `order` tells which one takes the next, given how many can.
fn in_parts(lists: &Lists, cuts: &[usize], mut order: impl FnMut(usize) -> usize) -> Encoded {
    let memory = Memory::unlimited();
    let cuts = cuts.iter().map(|&cut| cut.min(lists.len()));
    let ends = cuts.chain([lists.len()]);
    let mut start = 0;
    let mut parts: Vec<_> = ends
        .map(|end| {
            let mut part = ListWriter::new(&memory, node(start)).unwrap();
            let mut bytes = Vec::new();
            for list in &lists[start..end] {
                part.push(list.iter().copied(), &mut bytes).unwrap();
            }
            assert_eq!(part.data_bytes(), bytes.len() as u64);
            assert_eq!(part.lists(), node(end - start));
            start = end;
            (part, bytes)
        })
        .collect();
    while parts.len() > 1 {
        let i = order(parts.len() - 1);
        let next = parts.remove(i + 1);
        let part = parts.remove(i);
        parts.insert(i, joined(part, next));
    }
    let (all, mut data) = parts.remove(0);
    let entries = lists.iter().map(|l| l.len() as u64).sum::<u64>();
    assert_eq!((all.entries(), all.lists()), (entries, node(lists.len())));
    let index = all.finish(false, &mut data).unwrap();
    Encoded { index, data }
}

/// The parts joined from the first on, as a build does.
fn same_in_parts(lists: &Lists, whole: &Encoded, cuts: &[usize]) {
    assert!(&in_parts(lists, cuts, |_| 0) == whole, "cut at {cuts:?}");
}

/// Three parts that start and end at every place of two lines, joined from the first on and from
/// the last on: a part that starts inside a line takes one that ends it, or that ends in it too.
#[test]
fn parts_joined_in_any_order_give_the_same_bytes() {
    let list = |v: u32| rising([1, 16, 0, 3, 17, 15][ix(v % 6)], v, 1 + v * 40);
    let lists: Lists = (0..100).map(list).collect();
    let whole = encoded(&lists);
    for b in (0..=lists.len()).step_by(if MIRI { 33 } else { 1 }) {
        for a in (0..=b).step_by(if MIRI { 25 } else { 1 }) {
            for from_last in [false, true] {
                let order = |joins: usize| if from_last { joins - 1 } else { 0 };
                let parts = in_parts(&lists, &[a, b], order);
                assert!(
                    parts == whole,
                    "cut at {a} and {b}, last first: {from_last}"
                );
            }
        }
    }
}

/// A cut at every node of two lines, two cuts in one line, empty parts, and a part a node.
#[test]
fn parts_cut_anywhere_give_the_same_bytes() {
    let lists = every_line();
    let whole = encoded(&lists);
    let step = if MIRI { 130 } else { 1 };
    for cut in (0..=lists.len()).step_by(step) {
        same_in_parts(&lists, &whole, &[cut]);
        same_in_parts(&lists, &whole, &[cut, cut, cut + 1, cut + 20, cut + 60]);
    }
    let each: Vec<_> = (0..lists.len()).collect();
    same_in_parts(&lists, &whole, &each);
    same_in_parts(&Lists::new(), &encoded(&[]), &[0, 0]);
}

/// The record of the list of node `v`, written from the text of the specification (§ 1.2).
fn record(v: usize, list: &[u32]) -> Vec<u8> {
    let first = list[0].wrapping_sub(node(v)).cast_signed();
    let first = if first < 0 {
        2 * first.unsigned_abs() - 1
    } else {
        2 * first.unsigned_abs()
    };
    let gaps = list.windows(2).map(|w| w[1] - w[0] - 1);
    let words: Vec<_> = std::iter::once(first).chain(gaps).collect();
    let (mut control, mut data) = (Vec::new(), Vec::new());
    for four in words.chunks(4) {
        let mut byte = 0;
        for (i, word) in four.iter().enumerate() {
            let len = (1..4).find(|&b| *word < 1 << (8 * b)).unwrap_or(4);
            byte += (len - 1) * 4_u8.pow(u32::try_from(i).unwrap());
            data.extend_from_slice(&word.to_le_bytes()[..usize::from(len)]);
        }
        control.push(byte);
    }
    control.extend(data);
    control
}

/// The data of long lists alone is their records.
#[test]
fn the_records_are_those_of_the_specification() {
    let mut lists: Lists = every_line().into_iter().filter(|l| l.len() > 15).collect();
    lists.push(rising(16, u32::MAX - 15 * (1 << 27), 1 << 27));
    let records = lists.iter().enumerate().map(|(v, list)| record(v, list));
    assert!(encoded(&lists).data == records.collect::<Vec<_>>().concat());
}

/// The bytes do not depend on how many threads write them.
#[test]
fn any_number_of_threads_gives_the_same_bytes() {
    let mut lists = every_line();
    for v in 0..if MIRI { 0 } else { 20_000 } {
        lists.push(rising(v % 21, v, 1 + v % 700));
    }
    let of = |threads| {
        let threads = NonZeroUsize::new(threads).unwrap();
        par::with_threads(threads, || encoded(&lists)).unwrap()
    };
    let one = of(1);
    assert!(one == of(4) && one == in_parts(&lists, &[7000, 7001], |_| 0));
}

/// Each list takes the bytes that `list_bytes` says, and no more than the bound.
#[test]
fn the_bytes_of_each_list_are_told_before_it_is_written() {
    let lists = every_line();
    let mut sum = 0;
    for (v, list) in lists.iter().enumerate() {
        let bytes = list_bytes(node(v), list).unwrap();
        assert!(bytes <= list_bytes_bound(list.len() as u64), "node {v}");
        sum += bytes;
    }
    assert_eq!(encoded(&lists).data.len() as u64, sum);
    assert_eq!(
        (list_bytes(3, &[4, 4]), list_bytes(3, &[])),
        (None, Some(0))
    );
    let falls: Vec<_> = rising(20, 0, 1).into_iter().rev().collect();
    assert_eq!(list_bytes(3, &falls), None);
    // The lists that take the most: 4 bytes an entry, and 17 of them five control bytes.
    let most = |d: u32| {
        (0..d)
            .map(|j| (1 << 31) + j * (1 << 25))
            .collect::<Vec<_>>()
    };
    for d in [1, 15, 16, 17] {
        let bytes = list_bytes(0, &most(d)).unwrap();
        assert_eq!(
            bytes,
            u64::from(d) * 4 + if d < 16 { 0 } else { u64::from(d.div_ceil(4)) }
        );
        assert!(bytes <= list_bytes_bound(d.into()));
    }
    assert_eq!(list_bytes_bound(17), 73);
    assert_eq!(list_bytes_bound(u64::MAX), u64::MAX);
}

#[test]
fn lists_that_do_not_increase_are_refused() {
    let memory = Memory::unlimited();
    for list in [
        vec![4, 4],
        vec![5, 4],
        [rising(16, 0, 1), vec![15]].concat(),
    ] {
        let mut writer = ListWriter::new(&memory, 0).unwrap();
        let mut data = Vec::new();
        writer.push([1], &mut data).unwrap();
        let refused = writer.push(list.iter().copied(), &mut data);
        assert_eq!(refused, Err(EncodeError::NotIncreasing { node: 1 }));
        let offsets = [0, 0, list.len() as u64];
        assert_eq!(
            encode(&offsets, &list),
            Err(EncodeError::NotIncreasing { node: 1 })
        );
    }
    // Offsets from 0 to the targets' length that decrease on the way.
    assert!(matches!(
        encode(&[0, 2, 1, 2], &[1, 2]),
        Err(EncodeError::Offsets(_))
    ));
    // The last node that a graph can have, and one more.
    let mut writer = ListWriter::new(&memory, u32::MAX - 1).unwrap();
    writer.push([1], &mut Vec::new()).unwrap();
    let refused = writer.push([1], &mut Vec::new());
    assert!(matches!(refused, Err(EncodeError::Offsets(_))));
}

/// An output that says of each record that it is 2^47 bytes long.
struct Far(u64);

impl Output for Far {
    fn len(&self) -> u64 {
        self.0
    }

    fn put(&mut self, _: &[u8]) {}

    fn zeros(&mut self, _: usize) {
        self.0 += 1 << 47;
    }

    fn set(&mut self, _: u64, _: u8) {}
}

/// A place in the data has 48 bits.
#[test]
fn lists_past_what_a_line_can_say_are_refused() {
    let mut writer = ListWriter::new(&Memory::unlimited(), 0).unwrap();
    let mut far = Far(0);
    for v in 0..95 {
        let list = rising(if v % 48 == 0 { 16 } else { 0 }, v, 1);
        writer.push(list, &mut far).unwrap();
    }
    let refused = writer.push([], &mut far);
    assert!(
        matches!(refused, Err(EncodeError::Offsets(_))),
        "{refused:?}"
    );
}

/// What a writer keeps is held in the budget. One that reserved room for its lists holds
/// `bytes_for` them and no byte more, whether it writes them or takes them from a part, up to the
/// index; one byte less and it is refused. The index then keeps its own.
#[test]
fn a_writer_keeps_within_its_budget() {
    // Many long lists in wide lines, in lines that are not, and short ones.
    let wide = (0..100).map(|v| rising(400, v, 3)).collect();
    let long = (0..100).map(|v| rising(16, v, 1)).collect();
    for lists in [every_line(), wide, long, Lists::new(), vec![vec![]; 100]] {
        let entries = lists.iter().map(|l| l.len() as u64).sum();
        let room = ListWriter::bytes_for(node(lists.len()), entries);
        let whole = encoded(&lists);
        let write = |cut: usize, limit| {
            let budget = Arc::new(Budget::new(limit));
            let memory = Memory::new(budget.clone());
            let mut writer = ListWriter::new(&memory, 0)?;
            writer.reserve(node(lists.len()), entries)?;
            assert_eq!(budget.used(), room);
            let mut data = Vec::new();
            for list in &lists[..cut] {
                writer.push(list.iter().copied(), &mut data)?;
            }
            // The part has a budget of its own.
            let mut part = ListWriter::new(&Memory::unlimited(), node(cut))?;
            let mut bytes = Vec::new();
            for list in &lists[cut..] {
                part.push(list.iter().copied(), &mut bytes)?;
            }
            writer.append(part, &bytes, |b| {
                data.put(b);
                Ok::<_, EncodeError>(())
            })?;
            assert_eq!(budget.peak(), room);
            let index = writer.finish(false, &mut data)?;
            assert_eq!(budget.peak(), room + index.heap_bytes());
            Ok::<_, EncodeError>((index, budget))
        };
        let limit = room + index_bytes_bound(lists.len() as u64, entries);
        for cut in [0, 1, 47, 50, 96, lists.len()] {
            let (index, budget) = write(cut.min(lists.len()), limit).unwrap();
            assert_eq!(index, whole.index);
            assert_eq!(budget.used(), index.heap_bytes());
            drop(index);
            assert_eq!(budget.used(), 0);
        }
        for less in [0, 1000, room - 1] {
            assert!(matches!(write(0, less), Err(EncodeError::Budget(_))));
        }
    }
}

/// The most nodes and the longest list take more bytes than a 32-bit `usize` counts. A plan asks
/// for them on every target, so their bounds are the same there.
#[test]
fn the_bounds_of_the_largest_graphs_are_whole_on_every_target() {
    let lines = 64 * u64::from(u32::MAX.div_ceil(48));
    let writer = |nodes| ListWriter::bytes_for(nodes, 0);
    assert_eq!(writer(u32::MAX) - writer(0), lines);
    // The writers of the parts, and the one that joins them.
    assert!(encoder_bytes(u32::MAX, 0, 0, 1) > 2 * lines);
    let longest = u32::MAX.into();
    let batch = Batch::bytes_for(longest, 1);
    assert_eq!(batch - Batch::bytes_for(0, 1), 4 * longest);
    assert_eq!(Batch::held_for(longest, 1, Rounding::NONE), batch);
}

/// The table of 2^30 long lists in wide lines has 2^32 units, one more than a 32-bit `usize`
/// counts: a writer that makes room for them is refused by its budget, on every target.
#[test]
fn a_table_past_what_the_target_addresses_is_refused_by_the_budget() {
    let memory = Memory::new(Arc::new(Budget::new(1 << 20)));
    let mut writer = ListWriter::new(&memory, 0).unwrap();
    let refused = writer.reserve(1 << 30, 1 << 40);
    let most = 4 * u64::from(u32::MAX);
    assert!(
        matches!(&refused, Err(MemoryError::Budget(e)) if e.needed >= most),
        "{refused:?}"
    );
}

/// The merge of the first lists of `a` and `b`, as many as the shorter has, against the encoder
/// of their unions; and the degrees of the union.
fn merge_is_the_encoded_union(mut a: Lists, mut b: Lists) {
    let n = a.len().min(b.len());
    a.truncate(n);
    b.truncate(n);
    let union = |(a, b): (&Vec<u32>, &Vec<u32>)| {
        let mut union = [&a[..], b].concat();
        union.sort_unstable();
        union.dedup();
        union
    };
    let unions: Lists = a.iter().zip(&b).map(union).collect();
    let (ea, eb) = (encoded(&a), encoded(&b));
    let (aa, ab) = (
        Adjacency::new(&ea.index, &ea.data).unwrap(),
        Adjacency::new(&eb.index, &eb.data).unwrap(),
    );
    let budget = Arc::new(Budget::new(1 << 40));
    let (merged, held) = merge(&aa, &ab, &Memory::new(budget.clone())).unwrap();
    assert!(merged == encoded(&unions));
    // What it keeps, and no more, stays reserved.
    assert_eq!(held.bytes(), merged.data.len() as u64);
    assert_eq!(budget.used(), held.bytes() + merged.index.heap_bytes());
    let short = Memory::new(Arc::new(Budget::new(budget.used() - 1)));
    assert!(matches!(
        merge(&aa, &ab, &short),
        Err(EncodeError::Budget(_))
    ));
    // The degrees of the union, a node's own entry counted twice.
    let mut degrees = vec![0; n];
    union_degrees(&aa, &ab, &Memory::unlimited(), &mut degrees).unwrap();
    for (v, list) in unions.iter().enumerate() {
        assert_eq!(
            degrees[v],
            node(list.len() + usize::from(list.contains(&node(v))))
        );
    }
}

/// More nodes than one task of `merge` holds.
#[test]
#[cfg_attr(miri, ignore = "12,000 nodes")]
fn a_merge_over_many_tasks_is_the_encoded_union() {
    let lists = |seed: u32| -> Lists {
        let list = |v: u32| {
            let of = |k| (v * 7 + k * seed) % 9_000;
            let list = (0..(v ^ seed) % 23)
                .map(of)
                .collect::<std::collections::BTreeSet<_>>();
            list.into_iter().collect()
        };
        (0..(3 << 12) + 5).map(list).collect()
    };
    merge_is_the_encoded_union(lists(3), lists(11));
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn arbitrary_parts_give_the_same_bytes(
        lists in arb_lists(),
        cuts in proptest::collection::vec(any::<[prop::sample::Index; 2]>(), 0..6),
    ) {
        let mut at: Vec<_> = cuts.iter().map(|[at, _]| at.index(lists.len() + 1)).collect();
        at.sort_unstable();
        let mut order = cuts.iter().map(|[_, order]| order);
        let parts = in_parts(&lists, &at, |joins| order.next().unwrap().index(joins));
        prop_assert!(parts == encoded(&lists));
    }

    #[test]
    fn a_merge_is_the_encoded_union((a, b) in (arb_lists(), arb_lists())) {
        merge_is_the_encoded_union(a, b);
    }
}

/// The union of two lists takes no more bytes than both and what [`union_growth`] says of either:
/// lists of 0 to 18 entries next to their node, at one end of the ids, at the other and spread over
/// them, among so many nodes that a difference takes 1, 2, 3 and 4 bytes. The bound is reached, but
/// for one byte, where 14 entries near their node meet one far from it. And a merge takes no more
/// than [`merge_bytes_bound`], with either growth.
#[test]
#[cfg_attr(miri, ignore = "8 million nodes")]
fn a_union_grows_by_no_more_than_its_bound() {
    for (width, n) in [
        (1, 128_u32),
        (2, 129),
        (2, 1 << 15),
        (3, 40_000),
        (4, (1 << 23) + 1),
    ] {
        let growth: Vec<u64> = (0..=18)
            .map(|degree| {
                let mut lists = ListWriter::new(&Memory::unlimited(), 0).unwrap();
                let mut data = Vec::new();
                lists.push(0..degree, &mut data).unwrap();
                for _ in 1..n {
                    lists.push([], &mut data).unwrap();
                }
                let index = lists.finish(false, &mut data).unwrap();
                union_growth(&DegreeProfile::of(&index))
            })
            .collect();
        assert_eq!(growth[0], 0);
        let mut most = 0;
        for v in [0, n / 2, n - 1] {
            let lists_of = |d: u32| -> [Vec<u32>; 4] {
                let near = v.min(n - 1 - d);
                [
                    (near..near + d).collect(),
                    (0..d).collect(),
                    (n - d..n).collect(),
                    (0..d).map(|k| k * (n / d.max(1))).collect(),
                ]
            };
            for (x, y) in (0..=18).flat_map(|x| (0..=18).map(move |y| (x, y))) {
                for a in &lists_of(x) {
                    for b in &lists_of(y) {
                        let mut union = [&a[..], b].concat();
                        union.sort_unstable();
                        union.dedup();
                        let [a, b, union] = [a, b, &union].map(|l| list_bytes(v, l).unwrap());
                        let growth = growth[to_usize(x.into())].min(growth[to_usize(y.into())]);
                        assert!(union <= a + b + growth, "{n}: {v}, {x} and {y}");
                        assert!(union <= merge_bytes_bound(n, (x + y).into(), a + b, growth));
                        if (x, y) == (14, 1) {
                            most = most.max(union.saturating_sub(a + b));
                        }
                    }
                }
            }
        }
        assert_eq!(most, 14 * (width - 1), "{n} nodes");
        assert!(growth[14] <= most.max(14) + 1);
    }
}

/// Lists of two adjacencies that do not have the same nodes have no union.
#[test]
fn a_merge_of_other_nodes_is_refused() {
    let (a, b) = (encoded(&[vec![1]]), encoded(&[vec![1], vec![0]]));
    let (a, b) = (
        Adjacency::new(&a.index, &a.data).unwrap(),
        Adjacency::new(&b.index, &b.data).unwrap(),
    );
    let refused = merge(&a, &b, &Memory::unlimited());
    assert!(matches!(refused, Err(EncodeError::Offsets(_))));
    assert_eq!(to_usize(a.index().data_bytes()), 1);
}
