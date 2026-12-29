// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The logical digests of a graph (`docs/spec/eg-container.md` § 6, "Graph identity"
//! and "Column digests"). An oracle computes them again from the text of the spec, on
//! the lists and the values alone, and they must equal what `identity::compute` reads
//! from encoded sections; and they must not move when only the encoding does.
//!
//! Not run under Miri: safe code, and hashing makes it take minutes there.

#![forbid(unsafe_code)]
#![cfg(not(miri))]

use crate::support;

use std::alloc::Global;
use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::{Budget, ByteSource, Memory, MemorySource, Pages, Rounding, par};
use everygraph_format::adjacency::{AdjacencyIndex, ListWriter, index_bytes_bound};
use everygraph_format::columns::{
    Bits, CodeWidth, ColumnLayout, ColumnReader, ColumnSpec, ColumnType, ColumnWriter, Dictionary,
    MAX_LAYOUT_BYTES, SectionNames, Values, write_column,
};
use everygraph_format::container::{
    ColumnDigest, Container, GraphIdentity, Kind, Provenance, Writer, compact,
};
use everygraph_format::identity::{
    DigestError, Digests, GROUP, TASK_ARRAYS, compute, pass_bytes, seal,
};
use everygraph_format::verify::{Depth, verify};
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::*;
use support::{Unmapped, add_with_events, streamed};

type Mem = MemorySource<Vec<u8>>;

/// The heap, whose large blocks hold whole pages, as the maps of a native build do.
const WHOLE_PAGES: Pages = Pages::new("whole pages", &Global).with_rounding(|| Rounding {
    from: 1 << 17,
    page: 1 << 12,
});

/// A graph as lists of (neighbour, events), each list strictly increasing.
type Lists = Vec<Vec<(u32, u64)>>;

/// Spec § 6, "Graph identity", from its text (the oracle's).
fn oracle(directed: bool, lists: &Lists) -> [u8; 32] {
    everygraph_oracle::identity::graph_identity(directed, lists, |b| *blake3::hash(b).as_bytes())
}

/// The lists of the transpose of `lists`.
fn transpose(lists: &Lists) -> Lists {
    let mut out = vec![Vec::new(); lists.len()];
    for (v, list) in lists.iter().enumerate() {
        for &(t, m) in list {
            out[t as usize].push((u32::try_from(v).unwrap(), m));
        }
    }
    out
}

fn digests(w: &Writer<Mem>, directed: bool) -> Digests {
    compute(
        w.sink(),
        w.entries(),
        (directed, false),
        &Memory::unlimited(),
    )
    .unwrap()
}

/// A file holding `lists` as its out-adjacency, and nothing else.
fn graph(lists: &Lists) -> Writer<Mem> {
    let mut w = Writer::create(Mem::default()).unwrap();
    add_with_events(&mut w, "adjacency.out", lists);
    w
}

fn identity(lists: &Lists, directed: bool) -> GraphIdentity {
    digests(&graph(lists), directed).graph
}

/// `n` nodes, each with about `degree` random neighbours, each pair with 1 to
/// `events` events.
fn random(seed: u64, n: u32, degree: u32, events: u64) -> Lists {
    let mut rng = SplitMix64::new(seed);
    (0..n)
        .map(|_| {
            let mut list: Vec<u32> = (0..rng.next_u64() % u64::from(2 * degree + 1))
                .map(|_| u32::try_from(rng.next_u64() % u64::from(n)).unwrap())
                .collect();
            list.sort_unstable();
            list.dedup();
            list.into_iter()
                .map(|t| (t, 1 + rng.next_u64() % events))
                .collect()
        })
        .collect()
}

/// Graph families with the cases the groups must handle: no node, isolated nodes past
/// several multiples of the group, a hub whose list spans several runs of entries, a
/// multigraph, and a plain sparse graph.
fn families() -> Vec<(&'static str, Lists)> {
    let star = |n: u32| -> Lists {
        let mut lists = vec![(1..n).map(|t| (t, 1)).collect::<Vec<_>>()];
        lists.extend((1..n).map(|_| vec![(0, 1)]));
        lists
    };
    vec![
        ("no node", Vec::new()),
        ("isolated", vec![Vec::new(); 3 * GROUP as usize + 5]),
        ("star", star(3 * GROUP + 7)),
        ("multigraph", random(1, 3000, 4, 5)),
        ("sparse", random(2, 2 * GROUP + 100, 3, 1)),
        // Fewer nodes than a group and several groups of entries: the groups end at
        // runs of entries, not at multiples of the group.
        ("dense", random(4, 3000, 100, 3)),
    ]
}

#[test]
fn the_identity_is_the_spec_digest_of_the_lists() {
    for (family, lists) in families() {
        for directed in [false, true] {
            assert_eq!(
                identity(&lists, directed).as_bytes(),
                &oracle(directed, &lists),
                "{family}"
            );
        }
    }
    assert_eq!(identity(&Vec::new(), false), GraphIdentity::of_no_graph());
}

/// The pass over the graph of `w`, whose sections are read and not mapped, on one thread: one
/// task at a time, as [`pass_bytes`] counts for one length.
fn on_one_thread(w: &Writer<Mem>, memory: &Memory) -> Result<Digests, DigestError> {
    let pass = || compute(&Unmapped(w.sink()), w.entries(), (true, false), memory);
    par::with_threads(NonZeroUsize::MIN, pass).unwrap()
}

/// The pass holds at most [`pass_bytes`] for the longest list, whether that is given as
/// its length or as a build counts it, by items (at least its entries, and beyond the
/// node count on a multigraph).
///
/// When one group holds every list, the pass holds the bound to the byte, the index
/// counted at what it holds (the bound counts it by [`index_bytes_bound`], since a build
/// sizes the pass before the index is written): one byte less in any of its other terms
/// and the bound is below the pass.
#[test]
fn the_pass_holds_at_most_its_bound() {
    // Hubs, each with a list of more than a group, and a multigraph whose lists have
    // more events than the graph has nodes; one list of one entry and one of 1,000.
    let hubs: Lists = (0..3 * GROUP)
        .map(|v| match v {
            0..3 => (3..3 * GROUP).map(|t| (t, 1)).collect(),
            _ => (0..3).map(|t| (t, 1)).collect(),
        })
        .collect();
    let one_list = |degree: u32| -> Lists {
        let mut lists = vec![(0..degree).map(|t| (t, 1)).collect::<Vec<_>>()];
        lists.resize(degree.max(1) as usize, Vec::new());
        lists
    };
    let mut cases = families();
    cases.push(("hubs", hubs));
    cases.push(("heavy multigraph", random(3, 40, 30, 9)));
    cases.push(("a loop", one_list(1)));
    cases.push(("a list of 1,000", one_list(1000)));
    for (family, lists) in cases {
        let w = graph(&lists);
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        on_one_thread(&w, &memory).unwrap();
        let entries = lists.iter().map(Vec::len).sum::<usize>() as u64;
        let events: u64 = lists.iter().flatten().map(|&(_, m)| m).sum();
        let data = w.get("adjacency.out.data").unwrap().len;
        let longest = lists.iter().map(Vec::len).max().unwrap_or(0) as u64;
        let items = lists.iter().map(|l| l.iter().map(|&(_, m)| m).sum()).max();
        for list in [longest, items.unwrap_or(0)] {
            let bound = pass_bytes(
                lists.len() as u64,
                entries,
                data,
                (events > entries).then_some(events),
                &[list],
                Rounding::NONE,
            );
            assert!(
                budget.peak() <= bound,
                "{family}: {} above {bound}",
                budget.peak()
            );
        }
        if entries > 0 && lists.len() < GROUP as usize && entries < u64::from(GROUP) {
            let index = w.get("adjacency.out.index").unwrap();
            let index = w.sink().slice(index.offset..index.offset + index.len);
            let index = AdjacencyIndex::parse(index.unwrap()).unwrap().heap_bytes();
            let nodes = lists.len() as u64;
            let unused = index_bytes_bound(nodes, entries) - index;
            let bound = pass_bytes(
                nodes,
                entries,
                data,
                (events > entries).then_some(events),
                &[longest],
                Rounding::NONE,
            );
            assert_eq!(budget.peak(), bound - unused, "{family}");
        }
        assert_eq!(budget.used(), 0, "{family}");
    }
}

/// The data that is read for a group is its own lists and the short lists of the line where it
/// starts, which can lie between their records and the next: the bound counts them, and no more
/// than that.
#[test]
fn the_bound_counts_the_short_lists_before_a_group() {
    // Lists of 15 neighbours fill the lines up to a line that ends at entry 2^16 but for its
    // last node: the second group starts there, a list of 17. Lists of 17 are the rest of that
    // group. The neighbours are 2^23 nodes away and more, so that each takes 4 bytes; those of
    // the second group are past the last node, where the pass stops, with its bytes read.
    let (far, first) = (1_u32 << 23, 91 * 48 + 47_u32);
    let nodes = far + (1 << 17);
    let mut writer = ListWriter::new(&Memory::unlimited(), 0).unwrap();
    let mut data = Vec::new();
    let mut entries = 0_u64;
    for v in 0..nodes {
        let degree = match v {
            _ if (90 * 48..90 * 48 + 31).contains(&v) => 1,
            _ if (90 * 48..91 * 48).contains(&v) => 0,
            _ if v < first => 15,
            _ if v < first + 4000 => 17,
            _ => 0,
        };
        assert_eq!(entries == u64::from(GROUP), v == first && degree > 0);
        entries += u64::from(degree);
        let gap = if degree == 17 { (1 << 24) + 1 } else { 1 };
        let list = (0..degree).map(|i| v + far + i * gap);
        writer.push(list, &mut data).unwrap();
    }
    let index = writer.finish(false, &mut data).unwrap();
    let unused = index_bytes_bound(nodes.into(), entries) - index.heap_bytes();
    let mut w = Writer::create(Mem::default()).unwrap();
    for (name, kind, bytes) in [
        (
            "adjacency.out.index",
            Kind::ADJACENCY_INDEX,
            index.as_bytes(),
        ),
        ("adjacency.out.data", Kind::ADJACENCY_DATA, &data),
    ] {
        w.add_section(name, kind, bytes, None).unwrap();
    }
    let bound = |rounding| {
        let (nodes, data) = (nodes.into(), data.len() as u64);
        pass_bytes(nodes, entries, data, None, &[17], rounding) - unused
    };
    for pages in [Pages::HEAP, WHOLE_PAGES] {
        let budget = Arc::new(Budget::new(u64::MAX).with_pages(pages));
        let memory = Memory::from(Arc::clone(&budget));
        on_one_thread(&w, &memory).unwrap_err();
        let (peak, bound) = (budget.peak(), bound(pages.rounding()));
        assert!(
            peak <= bound && bound < peak + 16,
            "{peak} B against {bound} B"
        );
    }
}

/// A plan made before the pages are known adds a page for each of the [`TASK_ARRAYS`] of a task:
/// no less than its buffers are rounded up by, whatever the longest list, and not a page more.
#[test]
fn the_arrays_of_a_task_are_those_of_whole_pages() {
    let pages = WHOLE_PAGES.rounding();
    let bound = |longest, rounding| {
        let (nodes, entries, data) = (1 << 20, 1 << 26, 1 << 28);
        pass_bytes(nodes, entries, data, None, &[longest], rounding)
    };
    let added = (40_000..40_000 + 2 * pages.page)
        .map(|longest| bound(longest, pages) - bound(longest, Rounding::NONE))
        .max();
    let (least, most) = (pages.most(TASK_ARRAYS - 1), pages.most(TASK_ARRAYS));
    assert!((least + 1..=most).contains(&added.unwrap()), "{added:?}");
}

/// Two hubs in one task: both of its buffers grow once more for the second, and the old
/// block of each is freed before its new one is made.
#[test]
fn growing_hubs_in_one_task_stay_within_the_bound() {
    let n = 3 * GROUP;
    let lists: Lists = (0..n)
        .map(|v| {
            if v < 2 {
                (2 - v..n).map(|t| (t, 1)).collect()
            } else {
                Vec::new()
            }
        })
        .collect();
    let w = graph(&lists);
    let budget = Arc::new(Budget::new(u64::MAX));
    let memory = Memory::from(Arc::clone(&budget));
    compute(&Unmapped(w.sink()), w.entries(), (true, false), &memory).unwrap();
    let entries = lists.iter().map(Vec::len).sum::<usize>() as u64;
    let data = w.get("adjacency.out.data").unwrap().len;
    let longest = lists.iter().map(Vec::len).max().unwrap() as u64;
    let bound = pass_bytes(n.into(), entries, data, None, &[longest], Rounding::NONE);
    assert!(budget.peak() <= bound, "{} above {bound}", budget.peak());
}

/// The bound adds the longest lists of the tasks that can run at once: no more of them
/// than the pass has tasks, each list at most the node count, in any order.
#[test]
fn the_bound_adds_the_longest_lists_of_the_tasks_that_run() {
    let (nodes, entries, data) = (1 << 20, 1 << 26, 1 << 28);
    let bound = |longest: &[u64]| pass_bytes(nodes, entries, data, None, longest, Rounding::NONE);
    let one = bound(&[1 << 20]) - bound(&[]);
    assert!(one > 0);
    assert_eq!(
        bound(&[1 << 22]),
        bound(&[1 << 20]),
        "a list is at most `nodes`"
    );
    assert_eq!(bound(&[5, 1 << 20, 7]), bound(&[1 << 20, 7, 5]));
    assert!(bound(&[1 << 20, 1 << 20]) - bound(&[]) == 2 * one);
    // The longest list there is takes more bytes than a 32-bit `usize` counts.
    let (n, most) = (u64::from(u32::MAX), 1 << 40);
    let bound_of = |longest: &[u64]| pass_bytes(n, most, most, None, longest, Rounding::NONE);
    assert!(bound_of(&[n]) - bound_of(&[]) > 8 * n);
    // 2^20 nodes and 2^26 entries make 1,042 groups, 131 tasks of 8: a 132nd list adds
    // nothing.
    let lists = vec![1 << 20; 200];
    assert_eq!(bound(&lists), bound(&lists[..131]));
    assert!(bound(&lists[..130]) < bound(&lists[..131]));
}

proptest! {
    #![proptest_config(support::config())]

    #[test]
    fn small_graphs_match_the_oracle(
        n in 0_u32..60,
        degree in 0_u32..6,
        events in 1_u64..4,
        seed in any::<u64>(),
    ) {
        let lists = random(seed, n, degree, events);
        prop_assert_eq!(*identity(&lists, true).as_bytes(), oracle(true, &lists));
    }
}

#[test]
fn the_identity_changes_with_the_graph_and_with_nothing_else() {
    let lists = random(3, 2000, 4, 3);
    let id = identity(&lists, true);

    // What the identity leaves out: the in-adjacency, the dictionary, columns,
    // results, and the encoding of the file (a compaction rewrites every offset).
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_section("x.private", Kind::PRIVATE, b"first", None)
        .unwrap();
    add_with_events(&mut w, "adjacency.out", &lists);
    add_with_events(&mut w, "adjacency.in", &transpose(&lists));
    w.add_section(
        "ids.keys",
        Kind::ID_DICTIONARY,
        &support::bytes(1, 99),
        None,
    )
    .unwrap();
    let spec = ColumnSpec::new("age", ColumnType::UInt32, 2000);
    write_column(&mut w, "nodes", &spec, &vec![7_u32; 2000][..], None).unwrap();
    assert_eq!(digests(&w, true).graph, id);
    w.commit().unwrap();
    w.remove("x.private").unwrap();
    w.commit().unwrap();
    let file = Container::open(w.into_sink()).unwrap();
    let copy = Container::open(compact(&file, Mem::default(), |_| true).unwrap()).unwrap();
    assert_ne!(copy.entries()[0].offset, file.entries()[0].offset);
    let again = compute(
        copy.source(),
        copy.entries(),
        (true, false),
        &Memory::unlimited(),
    )
    .unwrap();
    assert_eq!(again.graph, id);

    // What it holds: directedness, a neighbour, an event, one more node.
    let mut changes = vec![(identity(&lists, false), "undirected")];
    let mut other = lists.clone();
    let v = other.iter().position(|l| !l.is_empty()).unwrap();
    let (t, m) = other[v].pop().unwrap();
    changes.push((identity(&other, true), "a pair less"));
    other[v].push((t, m + 1));
    changes.push((identity(&other, true), "an event more"));
    let mut other = lists.clone();
    other.push(Vec::new());
    changes.push((identity(&other, true), "an isolated node more"));
    for (changed, what) in changes {
        assert_ne!(changed, id, "{what}");
    }
}

/// The digest of `values` written as column `x` of `ty` in batches of `batch_rows`;
/// with null rows `nulls` (a validity bitmap) when some, in one batch.
fn column(
    ty: ColumnType,
    values: Values<'_>,
    rows: u64,
    batch_rows: u64,
    nulls: &[u8],
) -> ColumnDigest {
    let mut w = graph(&Vec::new());
    let spec = ColumnSpec {
        nullable: !nulls.is_empty(),
        batch_rows,
        ..ColumnSpec::new("x", ty, rows)
    };
    if nulls.is_empty() {
        write_column(&mut w, "nodes", &spec, values, None).unwrap();
    } else {
        let mut c = ColumnWriter::begin(&mut w, "nodes", &spec, None).unwrap();
        let validity = Bits {
            bytes: nulls,
            offset: 0,
            len: rows,
        };
        c.write_batch(&[values], &[validity]).unwrap();
        c.finish().unwrap();
    }
    digests(&w, false).columns["nodes/arrow/x"].0
}

#[test]
fn a_column_digest_is_of_its_values_not_of_their_encoding() {
    let values: Vec<i64> = (0..1000).map(|i| i * i - 300).collect();
    let rows = values.len() as u64;
    let whole = column(ColumnType::Int64, Values::I64(&values), rows, 1024, &[]);
    // Batches of another size: another Arrow file, the same values.
    for batch_rows in [8, 64, 256] {
        let d = column(
            ColumnType::Int64,
            Values::I64(&values),
            rows,
            batch_rows,
            &[],
        );
        assert_eq!(d, whole, "{batch_rows}");
    }

    // A value changed, a type changed, a row null: another digest.
    let mut changed = values.clone();
    changed[999] += 1;
    let mut seen = vec![whole];
    let unsigned: Vec<u64> = values.iter().map(|&v| v.cast_unsigned()).collect();
    let mut nulls = vec![0xFF_u8; 125];
    nulls[0] = 0xFE;
    let mut zero_first = values.clone();
    zero_first[0] = 0;
    for d in [
        column(ColumnType::Int64, Values::I64(&changed), rows, 1024, &[]),
        column(ColumnType::UInt64, Values::U64(&unsigned), rows, 1024, &[]),
        column(ColumnType::Int64, Values::I64(&zero_first), rows, 1024, &[]),
        column(ColumnType::Int64, Values::I64(&values), rows, 1024, &nulls),
    ] {
        assert!(!seen.contains(&d));
        seen.push(d);
    }

    // Text: the same strings by row, from dictionaries in another order and with
    // wider codes, is the same column.
    let text = |strings: &[&str], width: CodeWidth, codes: Values<'_>| {
        let (offsets, bytes) = Dictionary::parts(strings);
        let mut w = graph(&Vec::new());
        let spec = ColumnSpec {
            dictionary: Some(Dictionary {
                offsets: &offsets,
                bytes: &bytes,
            }),
            ..ColumnSpec::new("kind", ColumnType::Dictionary(width), 4)
        };
        write_column(&mut w, "edges", &spec, codes, None).unwrap();
        digests(&w, false).columns["edges/arrow/kind"].0
    };
    let swap_mint = text(&["swap", "mint"], CodeWidth::U8, Values::U8(&[1, 0, 0, 1]));
    assert_eq!(
        text(
            &["mint", "swap", "burn"],
            CodeWidth::U16,
            Values::U16(&[0, 1, 1, 0])
        ),
        swap_mint
    );
    assert_ne!(
        text(&["swap", "mint"], CodeWidth::U8, Values::U8(&[1, 0, 1, 1])),
        swap_mint
    );
    // The spec's digest, computed here from the values: int64 with nulls at rows 0 and
    // 700, written in batches of 256; booleans, one bit per row.
    let mut nulls = vec![0xFF_u8; 125];
    nulls[0] &= !1;
    nulls[700 / 8] &= !(1 << (700 % 8));
    let batched = {
        let mut w = graph(&Vec::new());
        let spec = ColumnSpec {
            nullable: true,
            batch_rows: 256,
            ..ColumnSpec::new("x", ColumnType::Int64, rows)
        };
        let mut c = ColumnWriter::begin(&mut w, "nodes", &spec, None).unwrap();
        for start in (0..1000).step_by(256) {
            let end = (start + 256).min(1000);
            let validity = Bits {
                bytes: &nulls,
                offset: start as u64,
                len: (end - start) as u64,
            };
            c.write_batch(&[Values::I64(&values[start..end])], &[validity])
                .unwrap();
        }
        c.finish().unwrap();
        digests(&w, false).columns["nodes/arrow/x"].0
    };
    let with_nulls: Vec<u8> = (0..1000)
        .flat_map(|i| if i == 0 || i == 700 { 0 } else { values[i] }.to_le_bytes())
        .collect();
    assert_eq!(
        *batched.as_bytes(),
        column_oracle((1, 64, 1), 1000, &with_nulls, &[0, 700])
    );
    assert_eq!(
        column(ColumnType::Int64, Values::I64(&values), rows, 1024, &nulls),
        batched
    );

    // Booleans, one bit per row: the same with another batch size, not when one flips.
    let flags: Vec<bool> = (0..100).map(|i| i % 3 == 0).collect();
    let mut flipped = flags.clone();
    flipped[50] ^= true;
    let b = |v: &[bool], batch| column(ColumnType::Bool, Values::Bool(v), 100, batch, &[]);
    assert_eq!(b(&flags, 8), b(&flags, 128));
    assert_ne!(b(&flags, 128), b(&flipped, 128));
    let bytes: Vec<u8> = flags.iter().map(|&f| u8::from(f)).collect();
    assert_eq!(
        *b(&flags, 8).as_bytes(),
        column_oracle((3, 0, 0), 100, &bytes, &[])
    );
    // Booleans with a null row in a later batch: a null row is a 0.
    let mut w = graph(&Vec::new());
    let spec = ColumnSpec {
        nullable: true,
        batch_rows: 8,
        ..ColumnSpec::new("x", ColumnType::Bool, 100)
    };
    let mut c = ColumnWriter::begin(&mut w, "nodes", &spec, None).unwrap();
    let mut valid = vec![0xFF_u8; 13];
    valid[50 / 8] &= !(1 << (50 % 8));
    for start in (0..100).step_by(8) {
        let end = (start + 8).min(100);
        let validity = Bits {
            bytes: &valid,
            offset: start as u64,
            len: (end - start) as u64,
        };
        c.write_batch(&[Values::Bool(&flags[start..end])], &[validity])
            .unwrap();
    }
    c.finish().unwrap();
    let mut bytes = bytes;
    bytes[50] = 0;
    assert_eq!(
        *digests(&w, false).columns["nodes/arrow/x"].0.as_bytes(),
        column_oracle((3, 0, 0), 100, &bytes, &[50])
    );
}

/// Spec § 6, "Column digests", from its text: the type's layout code and parameters,
/// the rows, the hash of the values' bytes and the hash of the null rows.
fn column_oracle(
    (code, p1, p2): (u8, u32, u32),
    rows: u64,
    values: &[u8],
    nulls: &[u64],
) -> [u8; 32] {
    let mut top = b"EGCOLUMN".to_vec();
    top.push(code);
    top.extend_from_slice(&p1.to_le_bytes());
    top.extend_from_slice(&p2.to_le_bytes());
    top.extend_from_slice(&rows.to_le_bytes());
    top.extend_from_slice(blake3::hash(values).as_bytes());
    let nulls: Vec<u8> = nulls.iter().flat_map(|r| r.to_le_bytes()).collect();
    top.extend_from_slice(blake3::hash(&nulls).as_bytes());
    *blake3::hash(&top).as_bytes()
}

/// A dictionary's digest follows the spec (per row, the string's length as `u32`, then
/// its bytes) however its strings fall on the pieces that are read at a time (4 KiB);
/// and a string that is not UTF-8 is refused where a character breaks and where the
/// string ends inside one.
#[test]
fn long_strings_are_hashed_and_checked_across_pieces() {
    // Characters of 2, 3 and 4 bytes that start on every byte before a piece ends, a
    // string that fills two pieces, and an empty one.
    let mut strings: Vec<String> = (4090..=4097)
        .flat_map(|k| ['é', '€', '😀'].map(|c| format!("{}{c}z", "a".repeat(k))))
        .collect();
    strings.extend(["b".repeat(8192), String::new()]);
    // Last: the one that the patches below break, found by its run of `q`.
    strings.push(format!("{}😀é", "q".repeat(4095)));
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    let codes: Vec<u16> = (0..refs.len())
        .rev()
        .map(|c| u16::try_from(c).unwrap())
        .collect();
    let (offsets, bytes) = Dictionary::parts(&refs);
    let mut w = graph(&Vec::new());
    let rows = u64::try_from(codes.len()).unwrap();
    let spec = ColumnSpec {
        dictionary: Some(Dictionary {
            offsets: &offsets,
            bytes: &bytes,
        }),
        ..ColumnSpec::new("s", ColumnType::Dictionary(CodeWidth::U16), rows)
    };
    write_column(&mut w, "nodes", &spec, Values::U16(&codes), None).unwrap();
    let values: Vec<u8> = codes
        .iter()
        .flat_map(|&c| {
            let s = refs[usize::from(c)].as_bytes();
            let len = u32::try_from(s.len()).unwrap().to_le_bytes();
            len.into_iter().chain(s.iter().copied())
        })
        .collect();
    assert_eq!(
        *digests(&w, false).columns["nodes/arrow/s"].0.as_bytes(),
        column_oracle((8, 0, 0), rows, &values, &[])
    );

    let file = w.sink().as_slice().unwrap().to_vec();
    let q = file
        .windows(4095)
        .position(|b| b.iter().all(|&c| c == b'q'))
        .unwrap();
    // The 4-byte character is bytes 4095..4099 of the string, across the end of the
    // first piece; `é` (C3 A9) ends it.
    for (at, byte) in [(q + 4097, b'A'), (q + 4099, 0xE2)] {
        let mut broken = file.clone();
        broken[at] = byte;
        let found = compute(
            &Mem::new(broken),
            w.entries(),
            (false, false),
            &Memory::unlimited(),
        );
        let error = found.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("not UTF-8"), "byte {at}: {error:?}");
    }
}

/// A `fixed_size_binary` column of `width` bytes and `rows` rows, random values from
/// `seed`, null where `null(row)`, in one batch: its digest is the spec's, computed here
/// from the values with a null row as zeros, as `identity::compute` reads it, as the
/// value check (`ColumnReader::check_values`) reads it, and as `verify --deep` checks it
/// against the digest that `seal` records.
#[allow(clippy::cast_possible_truncation)]
fn fixed_binary(width: u32, rows: u64, seed: u64, null: impl Fn(u64) -> bool) {
    let w = usize::try_from(width).unwrap();
    let mut rng = SplitMix64::new(seed);
    let given: Vec<u8> = (0..usize::try_from(rows).unwrap() * w)
        .map(|_| rng.next_u64() as u8)
        .collect();
    let mut stored = given.clone();
    let mut valid = vec![0_u8; usize::try_from(rows.div_ceil(8)).unwrap()];
    let nulls: Vec<u64> = (0..rows).filter(|&row| null(row)).collect();
    for row in 0..usize::try_from(rows).unwrap() {
        if null(row as u64) {
            stored[row * w..(row + 1) * w].fill(0);
        } else {
            valid[row / 8] |= 1 << (row % 8);
        }
    }
    let want = column_oracle((5, width, 0), rows, &stored, &nulls);

    let mut file = graph(&Vec::new());
    let spec = ColumnSpec {
        nullable: true,
        ..ColumnSpec::new("x", ColumnType::FixedSizeBinary(width), rows)
    };
    let mut c = ColumnWriter::begin(&mut file, "nodes", &spec, None).unwrap();
    if rows > 0 {
        let validity = Bits {
            bytes: &valid,
            offset: 0,
            len: rows,
        };
        c.write_batch(&[Values::Bytes(&given)], &[validity])
            .unwrap();
    }
    c.finish().unwrap();
    let computed = digests(&file, false).columns["nodes/arrow/x"].0;
    assert_eq!(*computed.as_bytes(), want, "compute, width {width}");

    let record = Provenance {
        parameters: [("directed", "false"), ("self_loops", "keep")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        ..Provenance::default()
    };
    seal(
        &mut file,
        "provenance/ingest",
        record,
        false,
        &Memory::unlimited(),
    )
    .unwrap();
    file.commit().unwrap();
    let file = file.into_sink();
    let container = Container::open(&file).unwrap();
    let names = SectionNames::new("nodes", "x");
    let section = container.section(&names.layout).unwrap();
    let mut layout = vec![0; usize::try_from(section.len()).unwrap()];
    section.read_at(0, &mut layout).unwrap();
    let layout = ColumnLayout::parse(&layout).unwrap();
    let column = ColumnReader::open(&layout, container.section(&names.column).unwrap()).unwrap();
    let (stats, checked) = column.check_values().unwrap();
    assert!(stats.is_none(), "width {width}");
    assert_eq!(*checked.as_bytes(), want, "check_values, width {width}");
    let report = verify(&file, Depth::Deep, &Memory::unlimited()).unwrap();
    assert!(
        report.problems.is_empty() && report.unchecked.is_empty(),
        "verify --deep, width {width}: {report:?}"
    );
}

/// Every width the spec allows a `fixed_size_binary` column, 1 to 2^20 bytes, is read
/// and digested as the spec says, through every reader of its values. Values of 20,000
/// bytes and wider are read 8 rows at a time, so 17 rows take three pieces of one batch.
/// A width of 0 is refused.
#[test]
fn a_fixed_size_binary_column_of_any_allowed_width_has_the_spec_digest() {
    for width in [1, 32, 33, 64, 20_000, 1 << 20] {
        fixed_binary(width, 17, u64::from(width), |row| row % 3 == 1);
    }
    let spec = ColumnSpec::new("x", ColumnType::FixedSizeBinary(0), 0);
    let mut file = graph(&Vec::new());
    assert!(write_column(&mut file, "nodes", &spec, Values::Bytes(&[]), None).is_err());
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(32))]

    /// [`fixed_binary`] at random widths, half of them up to 2^20 bytes, with random
    /// rows and null rows.
    #[test]
    fn fixed_size_binary_columns_of_random_widths_have_the_spec_digest(
        width in prop_oneof![1_u32..=96, 1_u32..=1 << 20],
        rows in 0_u64..20,
        nulls: u32,
        seed: u64,
    ) {
        fixed_binary(width, rows, seed, |row| nulls >> row & 1 == 1);
    }
}

/// A layout section is at most 16 MiB (spec): one byte more is refused before the
/// digest reserves memory to read it; one of 16 MiB is read, and refused as no layout.
#[test]
fn a_layout_section_past_16_mib_is_refused_before_it_is_read() {
    for (len, past) in [(MAX_LAYOUT_BYTES, false), (MAX_LAYOUT_BYTES + 1, true)] {
        let mut w = graph(&random(6, 10, 2, 1));
        w.add_section("nodes/arrow/x", Kind::COLUMN, b"x", None)
            .unwrap();
        let layout = vec![0; usize::try_from(len).unwrap()];
        w.add_section("nodes/layout/x", Kind::COLUMN_LAYOUT, &layout, None)
            .unwrap();
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        let e = compute(w.sink(), w.entries(), (true, false), &memory).unwrap_err();
        let e = e.to_string();
        assert_eq!(e.contains("exceeds 16 MiB"), past, "{len}: {e}");
        assert_eq!(
            budget.peak() > MAX_LAYOUT_BYTES,
            !past,
            "{len}: {}",
            budget.peak()
        );
    }
}

#[test]
fn columns_of_the_in_adjacency_and_of_results_have_no_digest() {
    let lists = random(4, 50, 3, 1);
    let mut w = graph(&lists);
    let rows: u64 = lists.iter().map(|l| l.len() as u64).sum();
    let ones = vec![1.0_f64; usize::try_from(rows).unwrap()];
    let spec = ColumnSpec::new("w", ColumnType::Float64, rows);
    for scope in ["adjacency.out.pair", "adjacency.in.pair"] {
        write_column(&mut w, scope, &spec, &ones[..], None).unwrap();
    }
    let found = digests(&w, true);
    let names: Vec<&String> = found.columns.keys().collect();
    assert_eq!(names, ["adjacency.out.pair/arrow/w"]);
}

/// `seal` records what a build records: the identity and the digests in a new record,
/// which becomes the record of the sections that had none; a section with a record of
/// its own keeps it.
#[test]
fn sealing_records_the_digests_for_the_sections_without_a_record() {
    let lists = random(5, 40, 3, 2);
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_provenance("provenance/other", &Provenance::default())
        .unwrap();
    w.add_section("x.private", Kind::PRIVATE, b"x", Some("provenance/other"))
        .unwrap();
    add_with_events(&mut w, "adjacency.out", &lists);
    let spec = ColumnSpec::new("age", ColumnType::UInt32, 40);
    write_column(&mut w, "nodes", &spec, &vec![3_u32; 40][..], None).unwrap();
    seal(
        &mut w,
        "provenance/ingest",
        Provenance::default(),
        true,
        &Memory::unlimited(),
    )
    .unwrap();
    let record = |name: &str| {
        w.get(name)
            .unwrap()
            .provenance
            .as_deref()
            .map(str::to_owned)
    };
    assert_eq!(record("x.private").as_deref(), Some("provenance/other"));
    for name in [
        "adjacency.out.index",
        "adjacency.out.data",
        "nodes/arrow/age",
        "nodes/layout/age",
    ] {
        assert_eq!(record(name).as_deref(), Some("provenance/ingest"), "{name}");
    }
    assert_eq!(record("provenance/other"), None);
    assert_eq!(
        w.graph_identity().unwrap().as_bytes(),
        &oracle(true, &lists)
    );
    let age = w.column_digest("nodes/arrow/age").unwrap();
    assert_eq!(age, Some(digests(&w, true).columns["nodes/arrow/age"].0));
}

/// Each entry of the longest list costs the pass no more than the bound adds for it: a
/// hub of three groups of entries against a hub of one, on the same nodes. The pass
/// holds the hub's ids, 4 bytes each, besides its records.
#[test]
fn the_bound_grows_with_the_longest_list_as_the_pass_does() {
    let n = 3 * GROUP + 7;
    let run = |hub: u32| {
        let mut lists: Lists = vec![Vec::new(); n as usize];
        lists[0] = (1..=hub).map(|t| (t, 1)).collect();
        let w = graph(&lists);
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        compute(&Unmapped(w.sink()), w.entries(), (true, false), &memory).unwrap();
        let data = w.get("adjacency.out.data").unwrap().len;
        let bound = pass_bytes(
            n.into(),
            hub.into(),
            data,
            None,
            &[hub.into()],
            Rounding::NONE,
        );
        assert!(
            budget.peak() <= bound,
            "hub {hub}: {} above {bound}",
            budget.peak()
        );
        (budget.peak(), bound)
    };
    let ((peak_1, bound_1), (peak_3, bound_3)) = (run(GROUP), run(3 * GROUP));
    let (pass, bound) = (peak_3 - peak_1, bound_3 - bound_1);
    assert!(
        pass <= bound,
        "the pass grows by {pass}, the bound by {bound}"
    );
}

/// A graph the digests cannot be computed from is refused with the reason: a part of the
/// out-adjacency missing (an `.events` section the index announces included), data of
/// another length than the index says, a column without its layout, and a budget with no
/// room for the first buffer.
#[test]
fn a_graph_without_its_parts_or_its_memory_is_refused_for_its_reason() {
    let lists: Vec<Vec<u32>> = vec![vec![1, 2], vec![0], vec![0]];
    let parts = |events: bool, extra: usize| {
        let (index, mut data) = streamed(&lists, events);
        data.resize(data.len() + extra, 0);
        (index, data)
    };
    let file = |sections: &[(&str, Kind, &[u8])]| {
        let mut w = Writer::create(Mem::default()).unwrap();
        for &(name, kind, bytes) in sections {
            w.add_section(name, kind, bytes, None).unwrap();
        }
        w
    };
    let (index, data) = parts(false, 0);
    let (announcing, _) = parts(true, 0);
    let (_, longer) = parts(false, 1);
    let (i, d) = (Kind::ADJACENCY_INDEX, Kind::ADJACENCY_DATA);
    let cases: [(Writer<Mem>, Memory, &str); 6] = [
        (
            file(&[("adjacency.out.data", d, &data)]),
            Memory::unlimited(),
            "no section adjacency.out.index",
        ),
        (
            file(&[("adjacency.out.index", i, &index)]),
            Memory::unlimited(),
            "no section adjacency.out.data",
        ),
        (
            file(&[
                ("adjacency.out.index", i, &announcing),
                ("adjacency.out.data", d, &data),
            ]),
            Memory::unlimited(),
            "no section adjacency.out.events",
        ),
        (
            file(&[
                ("adjacency.out.index", i, &index),
                ("adjacency.out.data", d, &longer),
            ]),
            Memory::unlimited(),
            "its header implies",
        ),
        (
            file(&[
                ("adjacency.out.index", i, &index),
                ("adjacency.out.data", d, &data),
                ("nodes/arrow/x", Kind::COLUMN, b"x"),
            ]),
            Memory::unlimited(),
            "no section nodes/layout/x",
        ),
        (
            file(&[
                ("adjacency.out.index", i, &index),
                ("adjacency.out.data", d, &data),
            ]),
            Memory::from(Arc::new(Budget::new(1))),
            "of the memory budget",
        ),
    ];
    for (w, memory, why) in cases {
        let error = compute(w.sink(), w.entries(), (true, false), &memory).unwrap_err();
        assert!(error.to_string().contains(why), "{why}: {error}");
    }
}
