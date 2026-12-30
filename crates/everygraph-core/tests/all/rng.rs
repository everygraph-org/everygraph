// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The counter-based generator: purposes are distinct, every part of the key changes a
//! draw, and the conversions stay in range. The hash mix is `SplitMix64`'s finalizer.

use everygraph_core::rng::{Purpose, below, draw, mix64};
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::*;

use crate::support::config;

proptest! {
    #![proptest_config(config())]

    /// `mix64` is the finalizer of `SplitMix64`: the oracle's generator, written apart,
    /// returns `mix64` of its state after each step of the golden gamma.
    #[test]
    fn mix64_is_the_finalizer_of_splitmix64(seed in any::<u64>()) {
        let mut generator = SplitMix64::new(seed);
        let mut state = seed;
        for _ in 0..4 {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            prop_assert_eq!(mix64(state), generator.next_u64());
        }
    }
}

#[test]
fn purposes_are_distinct() {
    for (i, a) in Purpose::ALL.iter().enumerate() {
        assert!(Purpose::ALL[i + 1..].iter().all(|b| a != b), "{a:?} twice");
    }
}

#[test]
fn every_part_of_the_key_changes_the_draw() {
    let other = Purpose::SCC_ORDER;
    let base = draw(1, Purpose::TEST, [2, 3, 4, 5]);
    assert_ne!(base, draw(2, Purpose::TEST, [2, 3, 4, 5]));
    assert_ne!(base, draw(1 << 32 | 1, Purpose::TEST, [2, 3, 4, 5]));
    assert_ne!(base, draw(1, other, [2, 3, 4, 5]));
    assert_ne!(base, draw(1, Purpose::TEST, [3, 3, 4, 5]));
    assert_ne!(base, draw(1, Purpose::TEST, [2, 4, 4, 5]));
    assert_ne!(base, draw(1, Purpose::TEST, [2, 3, 5, 5]));
    assert_ne!(base, draw(1, Purpose::TEST, [2, 3, 4, 6]));
    assert_eq!(base, draw(1, Purpose::TEST, [2, 3, 4, 5]));
}

#[test]
fn conversions_stay_in_range() {
    assert_eq!(below(u64::MAX, 10), 9);
    assert_eq!(below(0, 10), 0);
    assert_eq!(below(1 << 63, 10), 5);
    assert_eq!(below(u64::MAX, 0), 0);
    let mut counts = [0_u32; 6];
    for i in 0..6_000 {
        let k = below(draw(9, Purpose::TEST, [i, 0, 0, 0]), 6);
        counts[usize::try_from(k).expect("below 6")] += 1;
    }
    // 6,000 draws over 6 values: 1,000 each, standard deviation about 29.
    assert!(
        counts.iter().all(|&c| c.abs_diff(1_000) < 150),
        "{counts:?}"
    );
}
