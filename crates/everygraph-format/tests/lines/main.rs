// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The adjacency codec (`docs/spec/eg-adjacency.md`): every access path of every decoder against
//! the lists that were encoded, each rule of the index, damaged bytes, the writer cut into parts,
//! and the statistics.

#![forbid(unsafe_code)]

mod damage;
mod index;
mod reads;
mod stats;
#[path = "../support/mod.rs"]
mod support;
mod writer;

use everygraph_core::{Memory, MemoryKind, NodeId, Reservation};
use everygraph_format::adjacency::Decoder;
use everygraph_format::adjacency::lines::{Adjacency, Encoded, encode};
use everygraph_oracle::corpus::{Tier, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::ix;
use everygraph_oracle::projection::Projection;
use proptest::prelude::*;
use support::{MIRI, csr};

type Lists = Vec<Vec<u32>>;

fn encoded(lists: &[Vec<u32>]) -> Encoded {
    let (offsets, targets) = csr(lists);
    encode(&offsets, &targets).expect("valid lists")
}

/// The adjacency read with each decoder of the machine.
fn decoded(e: &Encoded) -> impl Iterator<Item = Adjacency<'_>> {
    let adjacency = Adjacency::new(&e.index, &e.data).expect("the data of the index");
    Decoder::available()
        .into_iter()
        .map(move |d| adjacency.with_decoder(d))
}

fn id(v: usize) -> NodeId {
    NodeId::try_from(v).expect("fewer than 2^32 nodes")
}

fn node(v: usize) -> u32 {
    id(v).get()
}

/// A list of `d` entries: `first`, then steps of `step`.
fn rising(d: u32, first: u32, step: u32) -> Vec<u32> {
    (0..d).map(|j| first + j * step).collect()
}

/// A buffer for one list, in no budget.
fn unlimited() -> (Vec<u32>, Reservation) {
    let held = Reservation::empty(&Memory::unlimited(), "list", MemoryKind::Anonymous);
    (Vec::new(), held)
}

/// `lists` lists of up to `longest` entries, whose targets gather at the ends of the widths.
fn arb_lists() -> impl Strategy<Value = Lists> {
    let target = prop_oneof![
        0u32..64,
        any::<u32>(),
        (u32::MAX - 64)..=u32::MAX,
        (2u32..32).prop_flat_map(|k| ((1u32 << k) - 2)..=(1u32 << k) + 2),
    ];
    let (lists, longest) = if MIRI { (6, 20) } else { (110, 40) };
    proptest::collection::vec(
        prop_oneof![
            3 => proptest::collection::btree_set(target.clone(), 0..5),
            1 => proptest::collection::btree_set(target, 0..longest),
        ]
        .prop_map(|list| list.into_iter().collect()),
        0..lists,
    )
}

/// The lists of both adjacencies of each graph of the oracle's corpus, each kept loop once
/// (`docs/spec/graph-semantics.md`): under Miri a few of the smallest.
fn corpus(mut check: impl FnMut(&Lists)) {
    let step = if MIRI { 40 } else { 1 };
    let mut checked = 0;
    for spec in specs(Tier::Ci).iter().step_by(step) {
        let g = generate(spec);
        if g.n > if MIRI { 100 } else { 1 << 16 } {
            continue;
        }
        let p = Projection::new(&g);
        for adjacency in [&p.out, &p.inn] {
            let list = |v| {
                let mut list = adjacency.list(v).to_vec();
                if p.kept_loops(v) > 0 {
                    list.insert(list.partition_point(|&u| ix(u) < v), node(v));
                }
                list
            };
            check(&(0..adjacency.n()).map(list).collect());
        }
        checked += 1;
    }
    assert!(checked >= if MIRI { 3 } else { 280 }, "{checked} graphs");
}

/// A run with a SIMD feature compiled in (the Miri SSSE3 run, AArch64, wasm `simd128`) really
/// tests it: the tests go through `Decoder::available()`.
#[test]
fn a_simd_decoder_compiled_in_is_available() {
    let names: Vec<_> = Decoder::available().iter().map(|d| d.name()).collect();
    assert_eq!(names[0], "scalar");
    if cfg!(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "ssse3"
    )) {
        assert!(names.contains(&"ssse3"), "{names:?}");
    }
    if cfg!(target_arch = "aarch64") {
        assert!(names.contains(&"neon"), "{names:?}");
    }
    if cfg!(all(target_arch = "wasm32", target_feature = "simd128")) {
        assert!(names.contains(&"simd128"), "{names:?}");
    }
    assert_eq!(Decoder::best().name(), *names.last().unwrap());
}
