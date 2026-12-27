// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Damaged bytes: an error, or lists, and the same from every decoder and every way to read; no
//! panic, and no read outside of the bytes.

use everygraph_core::NodeId;
use everygraph_format::adjacency::lines::{Adjacency, AdjacencyIndex, Batch};
use everygraph_format::adjacency::{DecodeError, Decoder, ListError};
use everygraph_oracle::{ix, to_usize};
use proptest::prelude::*;

use super::support::{MIRI, config};
use super::{Lists, arb_lists, encoded, rising, unlimited};

type Outcome = Result<Vec<u32>, DecodeError>;

fn decode(e: ListError) -> DecodeError {
    match e {
        ListError::Decode(e) => e,
        e => panic!("{e}"),
    }
}

/// Each list alone.
fn alone(adjacency: Adjacency<'_>, prefix: usize) -> Vec<Outcome> {
    let (mut buf, mut held) = unlimited();
    let mut list = |v| {
        let list = adjacency.neighbors_prefix(NodeId::new(v), prefix, &mut buf, &mut held);
        list.map(<[u32]>::to_vec).map_err(decode)
    };
    adjacency.nodes().map(&mut list).collect()
}

/// What a decoder makes of these bytes: each list alone, whole and its first entries, and parts of
/// each, after any running value. The other ways to read must agree with the lists alone.
fn outcomes(adjacency: Adjacency<'_>) -> Vec<Outcome> {
    let (index, nodes) = (adjacency.index(), adjacency.nodes());
    let lists = alone(adjacency, usize::MAX);
    let mut batch = Batch::default();
    let mut out = Vec::new();
    for v in nodes.clone() {
        let (d, list) = (ix(index.degree(NodeId::new(v))), &lists[ix(v)]);
        let whole = adjacency.decode_list(NodeId::new(v), &mut batch);
        assert_eq!(&whole.map(|()| batch.list(0).to_vec()), list, "node {v}");
        for (from, to) in [(4, 5), (4, 9), (4, d), (8, d)] {
            if from < to && to <= d {
                let got = adjacency.decode_part(NodeId::new(v), (from, v ^ 0x5bd1), to, &mut batch);
                out.push(got.map(|()| batch.list(0).to_vec()));
            }
        }
        if d > 4 {
            let previous = list.as_ref().map_or(0, |l| l[3]);
            let got = adjacency.decode_part(NodeId::new(v), (4, previous), d, &mut batch);
            assert_eq!(got.is_ok(), list.is_ok(), "node {v}");
            if let Ok(list) = list {
                assert_eq!(batch.list(0), &list[4..], "node {v}");
            }
        }
    }
    // Batches from here and there on: the lists alone, or the error of the first that has one.
    let first_error = |v: u32| lists[ix(v)..].iter().find_map(|list| list.clone().err());
    for from in nodes.clone().step_by(if MIRI { 30 } else { 5 }) {
        let got = adjacency.decode_nodes(from..nodes.end, usize::MAX, &mut batch);
        assert_eq!(got.err(), first_error(from));
        for (v, list) in batch.iter() {
            assert_eq!(Ok(list.to_vec()), lists[v.index()]);
        }
    }
    let prefixes: &[usize] = if MIRI { &[6] } else { &[1, 4, 6, 17] };
    for &prefix in prefixes {
        let heads = alone(adjacency, prefix);
        let mut some = nodes.clone().peekable();
        let got = adjacency.decode_picked(&mut some, prefix, usize::MAX, &mut batch);
        assert_eq!(got.err(), heads.iter().find_map(|list| list.clone().err()));
        for (v, list) in batch.iter() {
            let kept = &list[..prefix.min(list.len())];
            assert_eq!(Ok(kept.to_vec()), heads[v.index()]);
        }
        out.extend(heads);
    }
    let mut offsets = vec![0; nodes.len() + 1];
    let mut targets = vec![0; to_usize(index.entries())];
    let all = adjacency.decode_all(&mut offsets, &mut targets);
    assert_eq!(all.err(), first_error(0));
    if all.is_ok() {
        assert_eq!(
            targets,
            lists
                .iter()
                .flatten()
                .flatten()
                .copied()
                .collect::<Vec<_>>()
        );
    }
    out.extend(lists);
    out
}

/// Whether these bytes open and each list decodes; the same with every decoder.
fn decoders_agree(index: &[u8], data: &[u8]) -> bool {
    let Ok(index) = AdjacencyIndex::parse(index) else {
        return false;
    };
    let Ok(adjacency) = Adjacency::new(&index, data) else {
        return false;
    };
    let reference = outcomes(adjacency.with_decoder(Decoder::SCALAR));
    for decoder in Decoder::available() {
        let got = outcomes(adjacency.with_decoder(decoder));
        assert_eq!(got, reference, "{}", decoder.name());
    }
    reference.iter().all(Result::is_ok)
}

/// Short and long lists of each width, over two lines, one of them wide.
fn mixed() -> Lists {
    let mut lists: Lists = (0..52_u32)
        .map(|v| match v % 13 {
            0 => vec![],
            k if k < 5 => rising(3 * k + 1, v, 1 << (6 * k)),
            k => rising(k + 7, v * k, 1 + k * 40),
        })
        .collect();
    if !MIRI {
        lists[7] = rising(30_000, 9, 70_000);
    }
    lists
}

/// One bit of one byte changed, at each byte of the index and of the data in turn.
#[test]
fn a_bit_changed_anywhere_is_refused_or_read_as_every_decoder_reads_it() {
    let mut lists = mixed();
    if !MIRI {
        lists[7].truncate(60);
    }
    let e = encoded(&lists);
    let index = e.index.as_bytes();
    assert!(decoders_agree(index, &e.data));
    let mut opened = 0;
    let step = |bytes: usize| if MIRI { bytes / 4 } else { 1 };
    for at in (0..index.len()).step_by(step(index.len())) {
        let mut damaged = index.to_vec();
        damaged[at] ^= 1 << (at % 8);
        opened += u32::from(decoders_agree(&damaged, &e.data));
    }
    // No bit of the index can change unseen but the one of the events and a step between the
    // widths and degrees of two lists that keeps their bytes, which one bit is not.
    assert!(opened <= 1, "{opened}");
    let mut read = 0;
    for at in (0..e.data.len()).step_by(step(e.data.len())) {
        for bit in [at % 8, 7] {
            let mut damaged = e.data.clone();
            damaged[at] ^= 1 << bit;
            read += u32::from(decoders_agree(index, &damaged));
        }
    }
    assert!(read > 0, "a wrong list that increases reads as one");
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn damaged_lists_read_the_same(
        lists in arb_lists(),
        hits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..6),
    ) {
        let mut e = encoded(&lists);
        for (at, byte) in hits {
            if !e.data.is_empty() {
                let at = at.index(e.data.len());
                e.data[at] = byte;
            }
        }
        decoders_agree(e.index.as_bytes(), &e.data);
    }

    #[test]
    fn damaged_or_cut_indexes_are_refused_or_read_the_same(
        lists in arb_lists(),
        at in any::<prop::sample::Index>(),
        byte in any::<u8>(),
        cut in any::<prop::sample::Index>(),
    ) {
        let e = encoded(&lists);
        let mut index = e.index.as_bytes().to_vec();
        let at = at.index(index.len());
        index[at] = byte;
        decoders_agree(&index, &e.data);
        let cut = cut.index(index.len());
        prop_assert!(AdjacencyIndex::parse(&e.index.as_bytes()[..cut]).is_err());
        let short = &e.data[..e.data.len().saturating_sub(1)];
        prop_assert!(Adjacency::new(&e.index, short).is_err() || e.data.is_empty());
    }
}
