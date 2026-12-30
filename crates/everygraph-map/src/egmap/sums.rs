// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact sums and the float nearest to one. A sum is an integer in two's complement of as many
//! words of 64 bits as every sum of its values fits, the least significant first: in units of 1,
//! or for floats of a power of two that divides all of them. So no sum depends on an order, and a
//! float is rounded once.

use everygraph_core::{le, widen};

/// The exponent of the least float above 0, which divides every other.
const LEAST: i64 = -1074;
/// The bits that a float keeps.
const KEPT: i64 = 53;

/// The integer `m` below 2^53 and the exponent `e` with `|x| = m · 2^(e − 1074)`, for a finite
/// `x`, and whether it has a minus.
pub(crate) fn split(x: f64) -> (u64, u32, bool) {
    let bits = x.to_bits();
    let exponent = u32::try_from(bits >> 52 & 0x7FF).unwrap_or(0);
    let fraction = bits & ((1 << 52) - 1);
    match exponent {
        0 => (fraction, 0, x.is_sign_negative()),
        e => (fraction + (1 << 52), e - 1, x.is_sign_negative()),
    }
}

/// The two words of `x`.
pub(crate) fn halves(x: u128) -> [u64; 2] {
    let (low, high) = (x.to_le_bytes(), (x >> 64).to_le_bytes());
    [le::array(&low, 0), le::array(&high, 0)].map(u64::from_le_bytes)
}

/// Adds `x`, whose words after the last are `fill`, to `to`, in two's complement.
pub(crate) fn plus(to: &mut [u64], x: &[u64], fill: u64) {
    let mut carry = false;
    for (i, to) in to.iter_mut().enumerate() {
        // Past the last word a carry and a `fill` of ones are 0 together.
        if i >= x.len() && carry == (fill != 0) {
            break;
        }
        let x = x.get(i).copied().unwrap_or(fill);
        let (sum, over) = to.overflowing_add(x);
        let (sum, again) = sum.overflowing_add(u64::from(carry));
        (*to, carry) = (sum, over || again);
    }
}

/// Adds the finite `x` to `to`, in units of `2^(lowest − 1074)`: `lowest` is at most the exponent
/// that [`split`] gives of it, if it is not 0.
pub(crate) fn plus_float(to: &mut [u64], x: f64, lowest: u32) {
    let (mantissa, exponent, negative) = split(x);
    if mantissa == 0 {
        return;
    }
    let shift = exponent - lowest;
    let wide = u128::from(mantissa) << (shift % u64::BITS);
    let (wide, fill) = if negative {
        (wide.wrapping_neg(), u64::MAX)
    } else {
        (wide, 0)
    };
    plus(&mut to[(shift / u64::BITS) as usize..], &halves(wide), fill);
}

/// Adds the product of `a` and `b`, which have no sign, to `to`, which has room for it.
pub(crate) fn plus_product(to: &mut [u64], a: &[u64], b: &[u64]) {
    for (i, &a) in a.iter().enumerate() {
        let mut above = 0;
        for (to, &b) in to[i..].iter_mut().zip(b) {
            // At most (2^64 − 1)^2 and two words more: 2^128 − 1.
            let all = u128::from(a) * u128::from(b) + u128::from(*to) + u128::from(above);
            [*to, above] = halves(all);
        }
        plus(&mut to[i + b.len()..], &[above], 0);
    }
}

/// The size of `sum` without its sign, and whether it is below 0.
fn unsigned(sum: &[u64]) -> (Vec<u64>, bool) {
    let negative = sum.last().is_some_and(|w| w >> 63 == 1);
    let mut size: Vec<_> = (sum.iter())
        .map(|&w| if negative { !w } else { w })
        .collect();
    plus(&mut size, &[negative.into()], 0);
    (size, negative)
}

/// The float nearest to the integer `size`, which has no sign, times `2^exponent`; of two as near
/// the one whose last bit is 0. With `more`, the number is above that by less than one unit, and
/// `size` is not 0. `None` when it is not finite.
pub(crate) fn nearest(size: &[u64], more: bool, exponent: i64) -> Option<f64> {
    let place = |i: usize, bit: u32| i64::try_from(64 * widen(i)).map(|i| i + i64::from(bit));
    let some = |w: &u64| *w != 0;
    let (Some(low), Some(high)) = (size.iter().position(some), size.iter().rposition(some)) else {
        debug_assert!(!more);
        return Some(0.0);
    };
    let lowest = place(low, size[low].trailing_zeros()).ok()?;
    let bits = place(high, u64::BITS - size[high].leading_zeros()).ok()?;
    let bit = |at: i64| {
        let at = usize::try_from(at).ok();
        at.is_some_and(|at| size.get(at / 64).is_some_and(|w| w >> (at % 64) & 1 == 1))
    };
    // The bits below those that the float keeps, and as many above them where there are fewer.
    let below = (bits - KEPT).max(LEAST - exponent);
    let mut kept = (0..KEPT).fold(0_u64, |kept, i| kept | u64::from(bit(below + i)) << i);
    if bit(below - 1) && (more || lowest < below - 1 || kept & 1 == 1) {
        kept += 1;
    }
    // The first bit that is kept adds 1 to the exponent, but in a float below the least normal one.
    let exponent = u64::try_from(exponent + below - LEAST).ok()?;
    let value = (exponent < 0x7FE).then(|| f64::from_bits((exponent << 52) + kept));
    value.filter(|v| v.is_finite())
}

/// The float nearest to `sum` units of `2^(lowest − 1074)`; `None` when it is not finite.
pub(crate) fn rounded(sum: &[u64], lowest: u32) -> Option<f64> {
    let (size, negative) = unsigned(sum);
    let value = nearest(&size, false, i64::from(lowest) + LEAST)?;
    Some(if negative && value > 0.0 {
        -value
    } else {
        value
    })
}

/// The float nearest to the sum of the squares of the distances of `count` numbers from their
/// mean, `Σx² − (Σx)² / count`, by their exact sum `sum` and that of their squares `squares`, in
/// units of `2^(lowest − 1074)` and of the square of that, or of 1 for a `lowest` of `None`.
/// `None` when it is not finite.
pub(crate) fn spread(count: u64, sum: &[u64], squares: &[u64], lowest: Option<u32>) -> Option<f64> {
    if count == 0 {
        return Some(0.0);
    }
    let zeros = |len| std::iter::repeat_n(0, len).collect::<Vec<u64>>();
    let (size, _) = unsigned(sum);
    let mut square = zeros(2 * size.len());
    plus_product(&mut square, &size, &size);
    // `count · Σx² − (Σx)²`, above two words of 0: a quotient that is not 0 has 65 bits or more.
    let mut all = zeros(2 + square.len().max(squares.len() + 1));
    plus_product(&mut all[2..], squares, &[count]);
    square.iter_mut().for_each(|w| *w = !*w);
    plus(&mut all[2..], &square, u64::MAX);
    plus(&mut all[2..], &[1], 0);
    let mut rest = 0;
    for word in all.iter_mut().rev() {
        let dividend = u128::from(rest) << 64 | u128::from(*word);
        [*word, _] = halves(dividend / u128::from(count));
        [rest, _] = halves(dividend % u128::from(count));
    }
    let unit = lowest.map_or(0, |lowest| 2 * (i64::from(lowest) + LEAST));
    nearest(&all, rest > 0, unit - 128)
}

#[cfg(test)]
mod tests {
    use everygraph_oracle::rng::SplitMix64;

    use super::*;

    /// 2^`power`, below 2^1024.
    fn two_to(power: u32) -> f64 {
        f64::from_bits(u64::from(1023 + power) << 52)
    }

    /// Against the conversion of the language, which rounds as `nearest` does, for each number of
    /// bits; and with more below the last unit, which only a tie shows.
    #[test]
    fn the_nearest_float_is_that_of_the_language() {
        let mut rng = SplitMix64::new(3);
        for bits in 1..=128 {
            for _ in 0..200 {
                let wide = u128::from(rng.next_u64()) << 64 | u128::from(rng.next_u64());
                // Half of them near a tie.
                let kept = if rng.next_u64().is_multiple_of(2) {
                    u128::MAX << 127 >> 53
                } else {
                    u128::MAX
                };
                let x = (wide & kept | 1 << 127) >> (128 - bits);
                #[allow(clippy::cast_precision_loss)]
                let exact = [x as f64, (x | 1) as f64];
                assert_eq!(nearest(&halves(x), false, 0), Some(exact[0]), "{x}");
                if bits > 60 && x & 1 == 0 {
                    assert_eq!(nearest(&halves(x), true, 0), Some(exact[1]), "{x}");
                }
            }
        }
        let tie = 1 << 53 | 1;
        assert_eq!(nearest(&[tie], false, 0), Some(9_007_199_254_740_992.0));
        assert_eq!(nearest(&[tie], true, 0), Some(9_007_199_254_740_994.0));
    }

    #[test]
    fn the_ends_of_the_floats_are_rounded_as_the_middle() {
        let tiny = |units: u64| Some(f64::from_bits(units));
        // Halves of the least float.
        for (halves, more, units) in [
            (1, false, 0),
            (1, true, 1),
            (2, false, 1),
            (3, false, 2),
            (5, false, 2),
            (5, true, 3),
        ] {
            assert_eq!(nearest(&[halves], more, -1075), tiny(units), "{halves}");
        }
        assert_eq!(nearest(&[1], false, -1077), tiny(0));
        // The largest float below the normal ones, and what is rounded to the first of these.
        let first = 1_u64 << 52;
        assert_eq!(nearest(&[first - 1], false, -1074), tiny(first - 1));
        assert_eq!(nearest(&[2 * first - 1], false, -1075), tiny(first));
        assert_eq!(nearest(&[0, 0], false, 900), tiny(0));
        // The largest, and half a unit above it, which no float is nearest to.
        let most = 2 * first - 1;
        assert_eq!(nearest(&[most], false, 971), Some(f64::MAX));
        assert_eq!(nearest(&[4 * most + 1], true, 969), Some(f64::MAX));
        assert_eq!(nearest(&[2 * most + 1], false, 970), None);
        for exponent in [972, 973, 1024, 5000] {
            assert_eq!(nearest(&[most], false, exponent), None, "{exponent}");
        }
        assert_eq!(rounded(&[u64::MAX, u64::MAX], 1074), Some(-1.0));
        assert_eq!(rounded(&[0, 0], 0).map(f64::to_bits), Some(0));
    }

    /// Carries run through words of ones, up and down.
    #[test]
    fn a_sum_and_a_product_carry_through_every_word() {
        let mut sum = [u64::MAX, u64::MAX, 0, 7];
        plus(&mut sum, &[1], 0);
        assert_eq!(sum, [0, 0, 1, 7]);
        plus(&mut sum, &[u64::MAX], u64::MAX);
        assert_eq!(sum, [u64::MAX, u64::MAX, 0, 7]);
        plus(&mut sum, &[2, 0], 0);
        assert_eq!(sum, [1, 0, 1, 7]);
        // (2^128 − 1)^2 = 2^256 − 2^129 + 1.
        let mut square = [0; 5];
        plus_product(&mut square, &[u64::MAX; 2], &[u64::MAX; 2]);
        assert_eq!(square, [1, 0, u64::MAX - 1, u64::MAX, 0]);
        plus_product(&mut square, &[u64::MAX; 2], &[u64::MAX; 2]);
        assert_eq!(square, [2, 0, u64::MAX - 3, u64::MAX, 1]);
    }

    /// Against fractions of 128 bits, where they are exact: the spread of integers, and that of the
    /// same as floats.
    #[test]
    fn the_spread_of_some_numbers_is_the_nearest_float() {
        let mut rng = SplitMix64::new(9);
        for case in 0..3000 {
            let count = 1 + rng.below(9);
            let far = 1 << rng.below(40);
            let some: Vec<i64> = (0..count)
                .map(|_| rng.below(2 * far).cast_signed() - far.cast_signed())
                .collect();
            let (mut sum, mut squares, mut of_floats) = ([0; 2], [0; 3], [0; 40]);
            for &x in &some {
                plus(
                    &mut sum,
                    &[x.cast_unsigned()],
                    if x < 0 { u64::MAX } else { 0 },
                );
                plus_product(&mut squares, &[x.unsigned_abs()], &[x.unsigned_abs()]);
                plus_float(&mut of_floats, x as f64 / 8.0, 1000);
            }
            let exact: i128 = some.iter().map(|&x| i128::from(x)).sum();
            assert_eq!(rounded(&of_floats, 1000), Some(exact as f64 / 8.0));
            let square: i128 = some.iter().map(|&x| i128::from(x).pow(2)).sum();
            let above = (i128::from(count) * square - exact.pow(2)).unsigned_abs();
            // A quotient of 64 bits more than the float keeps, and a bit for what is below it.
            let shift = above.leading_zeros().min(100);
            let (shifted, count_of) = (above << shift, u128::from(count));
            let quotient = (shifted / count_of) | u128::from(shifted % count_of > 0);
            let expected = quotient as f64 / two_to(shift);
            let found = spread(count, &sum, &squares, None);
            assert_eq!(found, Some(expected), "{case}: {some:?}");
        }
        assert_eq!(spread(0, &[0], &[0], None), Some(0.0));
        // Of two of ±2^1023, 2^2047; of two of ±2^511, 2^1023.
        for (power, exact) in [(1023, None), (511, Some(two_to(1023)))] {
            let (mut sum, mut squares) = ([0; 2], [0; 2]);
            for sign in [1.0, -1.0] {
                let x = sign * two_to(power);
                let (mantissa, lowest, _) = split(x);
                plus_float(&mut sum, x, lowest);
                plus_product(&mut squares, &[mantissa], &[mantissa]);
                let found = spread(2, &sum, &squares, Some(lowest));
                assert!(sign > 0.0 || found == exact, "{found:?}");
            }
        }
    }
}
