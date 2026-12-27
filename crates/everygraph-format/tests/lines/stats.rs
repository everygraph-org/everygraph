// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `.stats` section of an adjacency (`docs/spec/eg-adjacency.md` § 3.3) against a naive count
//! of the lists: the counts of the index ([`DegreeProfile::of`]), the counts of the lists, and
//! the size of the in-lists ([`InListsCounter`]), which is that of the encoded transpose. The
//! section reads back to what was written, and bytes that break a rule are refused.

use std::collections::BTreeSet;

use everygraph_core::Memory;
use everygraph_format::adjacency::FormatError;
use everygraph_format::adjacency::lines::{
    AdjacencyIndex, AdjacencyStats, DEGREE_BUCKETS, DegreeProfile, GROUP_SHIFT, InLists,
    InListsCounter, ListCounts, MAX_RANGES, MAX_SECTION_BYTES,
};
use everygraph_oracle::to_usize;
use proptest::prelude::*;

use super::support::config;
use super::{Lists, arb_lists, corpus, encoded, node, rising};

/// The counts of § 3.3, from the lists, written without the crate's code.
#[derive(Debug, PartialEq, Eq)]
struct Naive {
    max_degree: u32,
    lists: Vec<u64>,
    bucket_entries: Vec<u64>,
    hubs: u64,
    hub_groups: u64,
    range_nodes: u64,
    ranges: Vec<u64>,
    loops: u64,
    gap_bits: u64,
}

fn naive(lists: &[Vec<u32>]) -> Naive {
    let n = lists.len() as u64;
    let entries: u64 = lists.iter().map(|l| l.len() as u64).sum();
    let mut out = Naive {
        max_degree: 0,
        lists: vec![0; 33],
        bucket_entries: vec![0; 33],
        hubs: 0,
        hub_groups: 0,
        range_nodes: 1,
        ranges: Vec::new(),
        loops: 0,
        gap_bits: 0,
    };
    while n.div_ceil(out.range_nodes) > 1024 {
        out.range_nodes *= 2;
    }
    out.ranges = vec![0; to_usize(n.div_ceil(out.range_nodes))];
    let mut groups = BTreeSet::new();
    for (v, list) in lists.iter().enumerate() {
        let d = list.len() as u64;
        // The bucket: the k with 2^(k−1) ≤ d < 2^k, by search.
        let k = (0..33).find(|&k| d < 1 << k).unwrap();
        out.lists[k] += 1;
        out.bucket_entries[k] += d;
        out.max_degree = out.max_degree.max(node(list.len()));
        // Longer than the mean: d > entries / n.
        if d * n > entries {
            out.hubs += 1;
            groups.insert(v / 16);
        }
        out.ranges[v / to_usize(out.range_nodes)] += d;
        let mut previous = i64::from(node(v));
        for (j, &t) in list.iter().enumerate() {
            let gap = if j == 0 {
                (i64::from(t) - previous).abs()
            } else {
                i64::from(t) - previous
            };
            // Binary digits of the gap.
            out.gap_bits += format!("{gap:b}").trim_start_matches('0').len() as u64;
            out.loops += u64::from(t as usize == v);
            previous = i64::from(t);
        }
    }
    out.hub_groups = groups.len() as u64;
    out
}

/// A binding of the sections a record was counted from; any value serves here.
const BOUND: [u8; 32] = [7; 32];

/// The in-lists of `lists`: list `t` holds each node whose list holds `t`.
fn transpose(lists: &Lists) -> Lists {
    let mut transpose = vec![Vec::new(); lists.len()];
    for (v, list) in lists.iter().enumerate() {
        for &t in list {
            transpose[t as usize].push(node(v));
        }
    }
    transpose
}

/// The size of the in-lists of `lists`: their transpose, encoded.
fn naive_in_lists(lists: &Lists) -> InLists {
    let transpose = transpose(lists);
    InLists {
        data_bytes: encoded(&transpose).data.len() as u64,
        max_degree: node(transpose.iter().map(Vec::len).max().unwrap_or(0)),
    }
}

/// The statistics as a writer computes them: the profile of the index, the list counts list by
/// list, and the in-lists entry by entry.
fn written(lists: &Lists) -> (AdjacencyIndex, AdjacencyStats) {
    let index = encoded(lists).index;
    let mut in_lists = InListsCounter::new(&Memory::unlimited(), index.nodes()).unwrap();
    let mut counts = ListCounts::default();
    for (v, list) in lists.iter().enumerate() {
        counts.add_list(node(v), list.iter().copied());
        for &t in list {
            in_lists.add(node(v), t);
        }
    }
    let stats = AdjacencyStats::new(DegreeProfile::of(&index), counts, in_lists.finish());
    (index, stats)
}

/// Every count against the naive one, and the section's bytes read back.
fn check(lists: &Lists) {
    let (index, stats) = written(lists);
    let d = stats.degrees();
    let got = Naive {
        max_degree: d.max_degree(),
        lists: d.bucket_lists().to_vec(),
        bucket_entries: d.bucket_entries().to_vec(),
        hubs: d.hubs(),
        hub_groups: d.hub_groups(),
        range_nodes: d.range_nodes(),
        ranges: d.range_entries().to_vec(),
        loops: stats.lists().loops,
        gap_bits: stats.lists().gap_bits,
    };
    assert_eq!(got, naive(lists));
    assert_eq!((d.nodes(), d.entries()), (index.nodes(), index.entries()));
    for power in 0..32 {
        let long = lists
            .iter()
            .map(|l| l.len() as u64)
            .filter(|&d| d >= 1 << power);
        let above = long.fold((0, 0), |(lists, entries), d| (lists + 1, entries + d));
        assert_eq!(d.at_least(power), above);
    }
    assert_eq!(stats.in_lists(), naive_in_lists(lists));
    let bytes = stats.to_bytes(&BOUND);
    assert_eq!(bytes.len(), AdjacencyStats::section_bytes(index.nodes()));
    assert!(bytes.len() <= MAX_SECTION_BYTES);
    assert_eq!(d.heap_bytes(), DegreeProfile::heap_bytes_for(index.nodes()));
    let parts = (d.clone(), stats.lists(), stats.in_lists());
    assert_eq!(stats.clone().into_parts(), parts);
    assert_eq!(
        AdjacencyStats::parse(&bytes, &index, &BOUND),
        Ok(Some(stats))
    );
}

#[test]
fn the_oracle_corpus_counts_as_the_naive_count() {
    corpus(check);
}

proptest! {
    #![proptest_config(config())]

    /// Targets above the nodes have no in-list: each is taken modulo their number.
    #[test]
    fn generated_lists_count_as_the_naive_count(lists in arb_lists()) {
        let n = node(lists.len());
        let below = |list: &Vec<u32>| {
            let list: BTreeSet<_> = list.iter().map(|t| t % n).collect();
            list.into_iter().collect()
        };
        check(&lists.iter().map(below).collect());
    }
}

/// Ranges: a range count up to 1,024, one past it doubling the range, and groups around their
/// boundaries.
#[test]
fn ranges_and_groups_on_their_boundaries() {
    let all = [0_u32, 1, 15, 16, 17, 1024, 1025, 2048, 2049, 70_000];
    for n in if cfg!(miri) { &all[..5] } else { &all[..] } {
        let list = |v| {
            if v % 37 == 0 {
                (0..40.min(*n)).collect()
            } else {
                vec![v]
            }
        };
        let lists = (0..*n).map(list).collect();
        check(&lists);
        let (_, stats) = written(&lists);
        let ranges = node(stats.degrees().range_entries().len());
        assert!(ranges <= MAX_RANGES);
        let per = node(to_usize(stats.degrees().range_nodes()));
        assert_eq!(ranges, n.div_ceil(per));
    }
    assert_eq!(1 << GROUP_SHIFT, 16);
    assert_eq!(DEGREE_BUCKETS, 33);
}

/// The bytes of the in-lists at the ends of their bounds: in-lists of 0, 1, 15, 16 and 17
/// entries, each of which takes the fewest bytes or the most. A record says one byte less than
/// the least that lists of its longest in-list can take, or one more than the most: refused.
#[test]
fn the_bytes_of_the_in_lists_are_within_their_bounds() {
    for d in [0_u32, 1, 15, 16, 17] {
        // Node 3 is in the lists of the `d` nodes after it: one byte an entry.
        let mut lists = vec![Vec::new(); 60];
        for v in 4..4 + d {
            lists[v as usize] = vec![3];
        }
        let (index, stats) = written(&lists);
        let control = if d > 15 { d.div_ceil(4) } else { 0 };
        let least = u64::from(d + control);
        assert_eq!(
            stats.in_lists(),
            InLists {
                data_bytes: least,
                max_degree: d
            }
        );
        assert_eq!(stats.in_lists(), naive_in_lists(&lists));
        let most = u64::from(4 * d) + if d > 15 { u64::from(5 * d / 17) } else { 0 };
        let mut bytes = stats.to_bytes(&BOUND);
        let mut parse = |data: u64| {
            bytes[112..120].copy_from_slice(&data.to_le_bytes());
            AdjacencyStats::parse(&bytes, &index, &BOUND)
        };
        for data in [least, most] {
            let read = parse(data).unwrap().unwrap();
            assert_eq!(read.in_lists().data_bytes, data);
        }
        for data in [least.wrapping_sub(1), most + 1] {
            let e = parse(data).unwrap_err();
            assert_eq!(
                e,
                FormatError::Invalid(".stats in-lists' data bytes do not fit the entries")
            );
        }
        // The lists that take the most: each entry 2^24 from the one before, and more from the
        // node than three bytes hold.
        let far = rising(d, 1 << 24, (1 << 24) + 1);
        let taken = everygraph_format::adjacency::lines::list_bytes(3, &far).unwrap();
        assert_eq!(taken, most, "{d} entries");
    }
}

/// The in-lists of every shape: short ones whose first or last entry takes the most bytes, on
/// both sides of the node, and long ones, in one count.
#[test]
#[cfg_attr(miri, ignore = "2^16 nodes")]
fn in_lists_of_every_width_count_as_encoded() {
    let n = (1 << 16) + 40;
    let mut inward: Lists = vec![Vec::new(); n];
    for d in 1..=20 {
        for (k, first) in [0, 40_000 - 200, 65_300].into_iter().enumerate() {
            for (j, step) in [1, 9, 700].into_iter().enumerate() {
                let t = 40_000 + 9 * d as usize + 3 * k + j;
                inward[t] = rising(d, first, step)
                    .into_iter()
                    .filter(|&v| v < node(n))
                    .collect();
            }
        }
    }
    let lists = transpose(&inward);
    assert!(transpose(&lists) == inward);
    check(&lists);
}

/// Bytes that break a rule of § 5 are refused: the magic, a record cut short, and counts that do
/// not add up or do not fit one another.
#[test]
fn bytes_that_break_a_rule_are_refused() {
    let (index, good) = forty();
    let parse = |b: &[u8]| AdjacencyStats::parse(b, &index, &BOUND);
    let set = |at: usize, value: u64, width: usize| {
        let mut b = good.clone();
        b[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
        b
    };
    assert!(matches!(parse(&good), Ok(Some(_))));
    assert_eq!(parse(&good[..15]), Err(FormatError::Truncated));
    assert_eq!(parse(&set(0, 0, 1)), Err(FormatError::BadMagic));
    assert!(matches!(
        parse(&good[..good.len() - 8]),
        Err(FormatError::Length { .. })
    ));
    // A count tied to others by a sum, one larger: the nodes, the entries, each bucket
    // and each range.
    let word = |at: usize| u64::from_le_bytes(good[at..at + 8].try_into().unwrap());
    let (nodes, entries, in_max) = (word(48), word(56), word(104));
    for at in [48, 56].into_iter().chain((128..good.len()).step_by(8)) {
        let damaged = parse(&set(at, word(at) + 1, 8));
        assert!(
            matches!(damaged, Err(FormatError::Invalid(_))),
            "word at {at}: {damaged:?}"
        );
    }
    // The counts checked by their shape: a longest list in another bucket or one that
    // its bucket's entries do not fit, more loops or gap bits than the entries allow,
    // fewer gap bits than the entries that are not loops, more hubs than nodes, too few groups,
    // and an in-list that is no list of these nodes and entries.
    for (at, value) in [
        (64, 1 << 31),
        (64, 1 << 32),
        (64, word(64) + 1),
        (72, entries + 1),
        (80, 32 * entries + 1),
        (80, entries - word(72) - 1),
        (88, nodes + 1),
        (96, 0),
        (96, nodes.div_ceil(16) + 1),
        (104, 0),
        (104, nodes + 1),
        (104, 1 << 32),
        (104, entries.div_ceil(nodes) - 1),
        (112, entries - 1),
        (112, 4 * entries + 1),
    ] {
        let damaged = parse(&set(at, value, 8));
        assert!(
            matches!(damaged, Err(FormatError::Invalid(_))),
            "{value} at {at}: {damaged:?}"
        );
    }
    // Within those bounds only the lists tell (`verify`).
    for (at, value) in [
        (72, word(72) + 1),
        (80, word(80) + 1),
        (104, in_max + 1),
        (112, word(112) + 1),
        (112, 4 * entries),
        (112, entries),
    ] {
        assert!(
            matches!(parse(&set(at, value, 8)), Ok(Some(_))),
            "{value} at {at}"
        );
    }
    for at in [120, 124] {
        assert!(matches!(
            parse(&set(at, 1, 4)),
            Err(FormatError::Invalid(_))
        ));
    }
}

/// A graph of 40 nodes, its index and its record.
fn forty() -> (AdjacencyIndex, Vec<u8>) {
    let list = |v: u32| (0..v % 9).map(|j| (v + j) % 40).collect::<BTreeSet<_>>();
    let lists = (0..40).map(|v| list(v).into_iter().collect()).collect();
    let (index, stats) = written(&lists);
    (index, stats.to_bytes(&BOUND))
}

/// What a reader ignores, as if the section were absent: a record of another version, earlier or
/// later, or with flags, one longer than its nodes give, and one counted from other sections.
#[test]
fn records_a_reader_cannot_use_read_as_absent() {
    let (index, good) = forty();
    let parse = |b: &[u8], bound: &[u8; 32]| AdjacencyStats::parse(b, &index, bound);
    for version in [1, 2, 4] {
        let mut other = good.clone();
        other[8] = version;
        other.resize(9000, 0xAB);
        for len in [16, good.len(), 9000] {
            assert_eq!(parse(&other[..len], &BOUND), Ok(None));
        }
    }
    let mut flagged = good.clone();
    flagged[12] = 1;
    assert_eq!(parse(&flagged, &BOUND), Ok(None));
    let mut longer = good.clone();
    longer.extend_from_slice(&[0xCD; 16]);
    assert_eq!(parse(&longer, &BOUND), Ok(None));
    assert_eq!(parse(&good, &[8; 32]), Ok(None));
}

/// The longest `.stats` section is that of a graph with the most ranges: 2^32 − 1
/// nodes.
#[test]
fn the_longest_section_is_that_of_the_most_ranges() {
    assert_eq!(AdjacencyStats::section_bytes(u32::MAX), MAX_SECTION_BYTES);
    assert!((0..20).all(|k| AdjacencyStats::section_bytes(1 << k) <= MAX_SECTION_BYTES));
}
