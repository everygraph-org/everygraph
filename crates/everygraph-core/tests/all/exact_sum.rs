// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `ExactSum` against xsum, an independent exact summation, in any order and chunking.

#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

use std::num::NonZeroUsize;

use everygraph_core::*;
use everygraph_core::{par, rng};

/// A value of either sign whose magnitude is spread over 2^-1074 to 2^1023, with
/// some exact zeros and subnormals.
fn wide(bits: u64) -> f64 {
    let magnitude = f64::from_bits(bits & 0x7FEF_FFFF_FFFF_FFFF);
    if bits >> 63 == 1 {
        -magnitude
    } else {
        magnitude
    }
}

fn values(n: u32, f: impl Fn(u64) -> f64) -> Vec<f64> {
    (0..n)
        .map(|i| f(rng::draw(7, rng::Purpose::TEST, [i, 0, 0, 0])))
        .collect()
}

/// The sum by the `xsum` crate. xsum 0.1.6 rounds some negative totals one unit
/// away from zero (the single value with bits `0xE329_C06B_253C_76B9` comes back
/// one unit larger in magnitude, its negation exactly), so a negative total is
/// taken from the negated values.
fn xsum(values: &[f64]) -> f64 {
    use xsum::Xsum;
    let plain = |values: &[f64]| {
        let mut sum = xsum::XsumLarge::new();
        sum.add_list(values);
        sum.sum()
    };
    let total = plain(values);
    if total < 0.0 {
        -plain(&values.iter().map(|x| -x).collect::<Vec<_>>())
    } else {
        total
    }
}

fn exact(values: &[f64]) -> f64 {
    values.iter().copied().collect::<ExactSum>().value()
}

#[test]
fn agrees_with_xsum() {
    let ranks = values(400, |x| crate::numerics_golden::unit_f64(x) * 1e-4);
    let wide_range = values(400, wide);
    let tiny = values(400, |x| f64::from_bits(x & 0x83FF_FFFF_FFFF_FFFF));
    let mut cancelling = values(200, |x| crate::numerics_golden::unit_f64(x) * 1e300);
    cancelling.extend(cancelling.clone().iter().map(|x| -x));
    cancelling.push(f64::MIN_POSITIVE / 3.0);
    for case in [ranks, wide_range, tiny, cancelling] {
        for n in [0, 1, 2, 17, case.len()] {
            let part = &case[..n];
            // xsum returns -0.0 for an empty sum; ours is +0.0.
            let expected = everygraph_core::math::canonical(xsum(part));
            assert_eq!(exact(part).to_bits(), expected.to_bits(), "{part:?}");
            let negated: Vec<f64> = part.iter().map(|x| -x).collect();
            let expected = everygraph_core::math::canonical(-expected);
            assert_eq!(exact(&negated).to_bits(), expected.to_bits(), "{part:?}");
        }
    }
}

#[test]
fn rounds_once_at_the_edges() {
    let cases: [(&[f64], f64); 8] = [
        (&[], 0.0),
        (&[-0.0, -0.0], 0.0),
        (&[1e308, 1.0, -1e308], 1.0),
        (&[f64::MAX, f64::MAX, -f64::MAX], f64::MAX),
        (&[f64::MAX, f64::MAX], f64::INFINITY),
        (&[-f64::MAX, -f64::MAX], f64::NEG_INFINITY),
        (&[f64::from_bits(1), f64::from_bits(1)], f64::from_bits(2)),
        // 1 + 2^-53 + 2^-1074 is just above the tie, so it rounds up.
        (
            &[1.0, f64::EPSILON / 2.0, f64::from_bits(1)],
            1.0 + f64::EPSILON,
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(exact(input).to_bits(), expected.to_bits(), "{input:?}");
    }
    assert_eq!(
        exact(&[1.0, f64::EPSILON / 2.0]),
        1.0,
        "a tie rounds to even"
    );
    assert_eq!(exact(&[f64::INFINITY, 1.0]), f64::INFINITY);
    assert_eq!(exact(&[f64::NEG_INFINITY, 1.0]), f64::NEG_INFINITY);
    let nan = everygraph_core::math::CANONICAL_NAN.to_bits();
    assert_eq!(exact(&[f64::INFINITY, f64::NEG_INFINITY]).to_bits(), nan);
    assert_eq!(exact(&[1.0, -f64::NAN]).to_bits(), nan);
}

/// The rank held by dangling nodes (here, a random third of the nodes) has the same bits
/// for chunks of 64 and 65,536 and for one sequential pass, while a plain `f64` fold over
/// the same chunks does not.
#[test]
fn dangling_mass_is_the_same_for_any_chunking_full_size() {
    let ranks: Vec<f64> = (0..70_000)
        .map(|i| match i % 3 {
            0 => {
                crate::numerics_golden::unit_f64(rng::draw(7, rng::Purpose::TEST, [i, 1, 0, 0]))
                    / 7e4
            }
            _ => 0.0,
        })
        .collect();
    let sequential = exact(&ranks);
    let chunked = |grain| {
        let grain = NonZeroUsize::new(grain).expect("non-zero");
        par::map_ranges(ranks.len(), grain, |range| {
            ranks[range].iter().copied().collect::<ExactSum>()
        })
    };
    let plain = |grain| {
        let grain = NonZeroUsize::new(grain).expect("non-zero");
        let parts = par::map_ranges(ranks.len(), grain, |range| {
            everygraph_core::math::sum(ranks[range].iter().copied())
        });
        everygraph_core::math::sum(parts)
    };
    for grain in [64, 65_536] {
        let parts = chunked(grain);
        let mut forward = ExactSum::new();
        parts.iter().for_each(|part| forward.merge(part));
        let mut backward = ExactSum::new();
        parts.iter().rev().for_each(|part| backward.merge(part));
        assert_eq!(forward.value().to_bits(), sequential.to_bits());
        assert_eq!(backward.value().to_bits(), sequential.to_bits());
    }
    assert_ne!(
        plain(64).to_bits(),
        plain(65_536).to_bits(),
        "the test would see a difference"
    );
}

/// An infinity in either part survives a merge, whatever the other part holds.
#[test]
fn a_merge_keeps_the_infinities_of_both_parts() {
    for infinity in [f64::INFINITY, f64::NEG_INFINITY] {
        let mut finite: ExactSum = [1.0].into_iter().collect();
        let infinite: ExactSum = [infinity].into_iter().collect();
        finite.merge(&infinite);
        assert_eq!(finite.value(), infinity);
        let mut infinite = infinite;
        infinite.merge(&[2.0].into_iter().collect());
        assert_eq!(infinite.value(), infinity);
    }
}
