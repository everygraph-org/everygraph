// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The adjacency reader on untrusted bytes: it never panics or reads out of bounds, every
//! decoder returns what the scalar one returns, and every way to read a list gives that list.
//!
//! The first byte picks how many of the first entries of a list some reads take, and the mode:
//! - even: the rest is raw input, a little-endian `u16` length of the index part, the
//!   index part, and the data part;
//! - odd: the first half of the rest describes a small graph (`lists`), which is encoded,
//!   decoded back (it must round-trip), and then damaged, with the bytes overwritten that the
//!   second half names. This reaches lists that go wrong at their end, and an index that
//!   disagrees with itself in one place, which raw input rarely does. The events of its entries
//!   are written and damaged in the same way: a reader of a few entries gives the offsets that
//!   the reader of all gives, or ones that rise.

use std::ops::Range;
use std::sync::Arc;

use everygraph_core::{Memory, MemoryKind, NodeId, Reservation};
use everygraph_format::adjacency::{Adjacency, AdjacencyIndex, Batch, encode};
use everygraph_format::adjacency::{
    AdjacencyEvents, DecodeError, Decoder, EventPlaces, ListError, encode_events,
};
use everygraph_fuzz_harness::{Linear, Outcome, Target};

pub const TARGET: Target = Target {
    name: "adjacency",
    run,
    // Work: the entries and lists that `outcomes` reads, eight times, with up to three
    // decoders. The most is what `lists` makes of 9 bytes and as many of damage: 31 entries
    // and 8 lists. Heap: the lists of the passes that keep them.
    work: Linear {
        per_byte: 192,
        fixed: 1 << 16,
    },
    heap: Linear {
        per_byte: 1024,
        fixed: 1 << 20,
    },
    file: None,
};

type Decoded = Result<Vec<u32>, DecodeError>;

/// The entries of a long list that a read of its first entries takes. A damaged list of 16 can
/// pass the end of its record from the fifth on.
const PREFIXES: [usize; 8] = [5, 1, 4, 8, 13, 16, 17, 30];

/// The lists of `nodes` from their bytes alone.
fn window<'a>(adjacency: Adjacency<'a>, data: &'a [u8], nodes: Range<u32>) -> Adjacency<'a> {
    let bytes = adjacency.index().data_ranges(nodes.clone());
    let bytes = bytes.map(|r| &data[r.start as usize..r.end as usize]);
    Adjacency::window(adjacency.index(), nodes, bytes)
        .expect("the bytes of the lists")
        .with_decoder(adjacency.decoder())
}

/// Each list alone, its first `prefix` entries.
fn alone(adjacency: Adjacency<'_>, prefix: usize) -> Vec<Decoded> {
    let mut buf = Vec::new();
    let mut held = Reservation::empty(&Memory::unlimited(), "list", MemoryKind::Anonymous);
    let mut list = |v| match adjacency.neighbors_prefix(NodeId::new(v), prefix, &mut buf, &mut held)
    {
        Ok(list) => Ok(list.to_vec()),
        Err(ListError::Decode(e)) => Err(e),
        Err(e) => panic!("no budget refuses a list: {e}"),
    };
    adjacency.nodes().map(&mut list).collect()
}

/// A batch holds the first `prefix` entries of `want`, or its error is that of the first list
/// that has one.
fn same<'a>(
    got: Option<DecodeError>,
    batch: &Batch,
    prefix: usize,
    want: impl Iterator<Item = &'a Decoded> + Clone,
) {
    let error = want.clone().find_map(|list| list.as_ref().err().cloned());
    assert_eq!(got, error);
    if error.is_none() {
        assert_eq!(batch.len(), want.clone().count());
        for (list, want) in batch.iter().zip(want) {
            let first = &list.targets[..list.targets.len().min(prefix)];
            assert_eq!(Ok(first), want.as_deref(), "{:?}", list.node);
        }
    }
}

/// What a decoder makes of these bytes: each list alone, its first `prefix` entries, and as many
/// from the fourth on, after a value that is not theirs. The other ways to read agree with the
/// lists alone, and so does a read of a list whose bytes nothing follows.
fn outcomes(
    adjacency: Adjacency<'_>,
    data: &[u8],
    prefix: usize,
    seen: &mut Outcome,
) -> Vec<Decoded> {
    let (index, nodes) = (adjacency.index(), adjacency.index().nodes());
    let (lists, heads) = (alone(adjacency, usize::MAX), alone(adjacency, prefix));
    let mut out = [&lists[..], &heads].concat();
    let mut batch = Batch::default();
    for (v, list) in (0..nodes).zip(&lists) {
        let own = window(adjacency, data, v..v + 1);
        let got = own.decode_list(NodeId::new(v), &mut batch);
        assert_eq!(&got.map(|got| got.targets.to_vec()), list, "node {v}");
        assert_eq!(alone(own, prefix)[0], heads[v as usize], "node {v}");
        let degree = index.degree(NodeId::new(v)) as usize;
        if degree > 4 {
            let [whole, own] = [adjacency, own].map(|adjacency| {
                let to = degree.min(4 + prefix);
                let got = adjacency.decode_part(NodeId::new(v), (4, v), to, &mut batch);
                got.map(<[u32]>::to_vec)
            });
            assert_eq!(own, whole, "node {v}");
            out.push(whole);
        }
    }
    let mut at = 0;
    while at < nodes {
        let end = index.batch_end(at..nodes, 100);
        let own = at as usize..end as usize;
        let got = adjacency.decode_nodes(at..nodes, 100, &mut batch);
        assert!(got.is_err() || got == Ok(end));
        same(got.err(), &batch, usize::MAX, lists[own.clone()].iter());
        let window = window(adjacency, data, at..end);
        let got = window.decode_nodes(at..end, usize::MAX, &mut batch);
        same(got.err(), &batch, usize::MAX, lists[own.clone()].iter());
        let picked = own.filter(|v| v % 3 != 1);
        let some: Vec<_> = picked.clone().map(|v| v as u32).collect();
        let got = window.decode_picked(&some, prefix, usize::MAX, &mut batch);
        same(got.err(), &batch, prefix, picked.map(|v| &heads[v]));
        at = end;
    }
    let mut offsets = vec![0; nodes as usize + 1];
    let mut targets = vec![0; index.entries() as usize];
    let all = adjacency.decode_all(&mut offsets, &mut targets);
    let error = lists.iter().find_map(|list| list.as_ref().err());
    assert_eq!(all.as_ref().err(), error);
    if all.is_ok() {
        assert!(targets.iter().eq(lists.iter().flatten().flatten()));
    }
    let entries: usize = out.iter().flatten().map(|list| 1 + list.len()).sum();
    seen.work(8 * (out.len() + entries));
    out
}

fn check(index: &[u8], data: &[u8], prefix: usize, seen: &mut Outcome) {
    let Ok(index) = AdjacencyIndex::parse(index) else {
        return;
    };
    let Ok(adjacency) = Adjacency::new(&index, data) else {
        return;
    };
    let reference = outcomes(adjacency.with_decoder(Decoder::SCALAR), data, prefix, seen);
    seen.see(&reference);
    for decoder in Decoder::available() {
        let got = outcomes(adjacency.with_decoder(decoder), data, prefix, seen);
        assert_eq!(got, reference, "{}", decoder.name());
    }
}

/// What `encode` wrote decodes to the lists it was given.
fn round_trip(index: &[u8], data: &[u8], offsets: &[u64], targets: &[u32]) {
    let index = AdjacencyIndex::parse(index).expect("an encoded index parses");
    let adjacency = Adjacency::new(&index, data).expect("encoded data opens");
    let mut got_offsets = vec![0; offsets.len()];
    let mut got = vec![0; targets.len()];
    let read = adjacency.decode_all(&mut got_offsets, &mut got);
    assert!(
        read.is_ok() && got_offsets == offsets && got == targets,
        "a round trip changed the lists"
    );
}

/// The lists that `bytes` describes, 9 bytes each: the entries of the list and the empty lists
/// after it, its first entry, and seven steps, taken again and again.
fn lists(bytes: &[u8]) -> (Vec<u64>, Vec<u32>) {
    let (mut offsets, mut targets) = (vec![0], Vec::new());
    for [size, first, steps @ ..] in bytes.as_chunks::<9>().0 {
        let far = |b: u8| u32::from(b) << (b % 29);
        let mut next = Some(far(*first));
        for step in steps.iter().cycle().take(usize::from(size % 32)) {
            let Some(x) = next else { break };
            targets.push(x);
            next = x.checked_add(far(*step)).and_then(|x| x.checked_add(1));
        }
        offsets.extend(vec![targets.len() as u64; 1 + usize::from(size / 32)]);
    }
    (offsets, targets)
}

/// The events of the entries of `index`, as many of each as `described` says, with the bytes that
/// `damage` names overwritten.
fn events(index: &AdjacencyIndex, (described, damage): (&[u8], &[u8]), prefix: usize) {
    let entries = index.entries();
    let of_each = described.iter().map(|&b| 1 + (u64::from(b) << (b % 9)));
    let of_each = of_each.cycle().take(entries as usize);
    // The index says that a pair repeats.
    let mut flagged = index.as_bytes().to_vec();
    flagged[12] |= 2;
    let index = AdjacencyIndex::parse(&flagged).expect("an index with events");
    let Ok(mut section) = encode_events(entries, of_each.clone().sum(), of_each) else {
        return;
    };
    for [_, at, byte] in damage.as_chunks::<3>().0 {
        // Not the header, which `parse` holds to the index.
        let at = 32 + usize::from(*at) % (section.len() - 32);
        section[at] = *byte;
    }
    let parsed = || AdjacencyEvents::parse(&section, &index).expect("the header as it was written");
    let all = parsed();
    let whole = all.check();
    let few = match EventPlaces::of(&all) {
        Ok(places) => parsed().with_places(Arc::new(places)),
        Err(_) => return assert!(whole.is_err(), "no places for offsets that are right"),
    };
    for from in (0..entries).step_by(prefix) {
        let some = prefix.min((entries - from) as usize) + 1;
        let (mut got, mut want) = (vec![0; some], vec![0; some]);
        let read = few.offsets(from, &mut got);
        if whole.is_ok() {
            all.offsets(from, &mut want)
                .expect("offsets that are right");
            assert_eq!((read, &got), (Ok(()), &want), "from {from}");
        } else if read.is_ok() {
            assert!(got.is_sorted_by(|a, b| a < b), "from {from}: {got:?}");
            assert!(got[some - 1] <= all.events(), "from {from}: {got:?}");
        }
    }
}

fn structured(bytes: &[u8], prefix: usize, seen: &mut Outcome) {
    let (described, damage) = bytes.split_at(bytes.len() / 2);
    let (offsets, targets) = lists(described);
    let mut e = encode(&offsets, &targets).expect("lists that increase");
    let mut index = e.index.as_bytes().to_vec();
    round_trip(&index, &e.data, &offsets, &targets);
    events(&e.index, (described, damage), prefix);
    seen.work(4 * targets.len());
    for [part, at, byte] in damage.as_chunks::<3>().0 {
        let index_or_data = if part & 1 == 1 {
            &mut index
        } else {
            &mut e.data
        };
        if !index_or_data.is_empty() {
            let at = usize::from(u16::from_le_bytes([*at, part >> 1])) % index_or_data.len();
            index_or_data[at] = *byte;
        }
    }
    check(&index, &e.data, prefix, seen);
}

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some((&mode, rest)) = bytes.split_first() else {
        return;
    };
    let prefix = PREFIXES[usize::from(mode >> 1) % PREFIXES.len()];
    if mode & 1 == 1 {
        structured(rest, prefix, seen);
    } else if let Some((len, rest)) = rest.split_first_chunk() {
        let len = usize::from(u16::from_le_bytes(*len)).min(rest.len());
        let (index, data) = rest.split_at(len);
        check(index, data, prefix, seen);
    }
}
