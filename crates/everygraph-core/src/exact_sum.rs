// SPDX-License-Identifier: Apache-2.0 OR MIT

//! An exact sum of `f64` values: the same bits for any order and any split into parts.

use crate::math::CANONICAL_NAN;

/// Bits per digit of the accumulator.
const DIGIT_BITS: u32 = 32;
/// Digits 0..=65 cover every bit an `f64` can have (2^-1074 to 2^1023); the two above
/// them take the carries of up to 2^64 additions of `f64::MAX`.
const DIGITS: usize = 68;
/// The weight of bit 0 of digit 0: 2^-1074, the smallest subnormal.
const LOWEST_EXPONENT: i32 = -1074;
/// Additions between two carry passes. Each adds less than 2^32 to a digit, so a digit
/// stays below 2^63 in magnitude.
const PENDING_LIMIT: u32 = 1 << 30;

/// The exact sum of the `f64` values added to it, rounded to nearest only when read.
///
/// For global scalars — a total weight, a modularity, the rank held by dangling nodes, a
/// residual — whose parts are summed per chunk: each chunk adds its values into its own
/// `ExactSum`, and the parts are merged in any order. The value does not depend on the
/// chunk size, the thread count or the merge order (rule R6 of
/// `docs/spec/numerics.md`), so a reduction tree does not have to be fixed.
///
/// It is a long fixed-point accumulator, like the "small superaccumulator" of Neal
/// (arXiv 1505.05571): 68 signed digits of 32 bits, with carries propagated every 2^30
/// additions and before a merge or a read. An addition costs a few integer operations.
///
/// The value is the exact sum rounded once to the nearest `f64` (ties to even), so it
/// is infinite only if that rounded value is: `f64::MAX + f64::MAX - f64::MAX` is
/// `f64::MAX`. An exact zero is +0.0. Infinite inputs give an infinity of their sign;
/// a NaN, or infinities of both signs, give [`CANONICAL_NAN`].
#[derive(Clone, Debug)]
pub struct ExactSum {
    digits: [i64; DIGITS],
    /// Below `PENDING_LIMIT`; every digit but the last is smaller in magnitude than
    /// `(pending + 1) * 2^32`.
    pending: u32,
    positive_infinity: bool,
    negative_infinity: bool,
    nan: bool,
}

impl Default for ExactSum {
    fn default() -> Self {
        Self::new()
    }
}

impl ExactSum {
    /// An empty sum, whose value is +0.0.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            digits: [0; DIGITS],
            pending: 0,
            positive_infinity: false,
            negative_infinity: false,
            nan: false,
        }
    }

    /// Adds `x`.
    pub fn add(&mut self, x: f64) {
        if !x.is_finite() {
            if x.is_nan() {
                self.nan = true;
            } else if x > 0.0 {
                self.positive_infinity = true;
            } else {
                self.negative_infinity = true;
            }
            return;
        }
        let bits = x.to_bits();
        let biased_exponent = (bits >> 52) & 0x7FF;
        let fraction = bits & ((1 << 52) - 1);
        // x = mantissa · 2^(LOWEST_EXPONENT + position)
        let (mantissa, position) = match biased_exponent {
            0 => (fraction, 0),
            e => (fraction | (1 << 52), e - 1),
        };
        if mantissa == 0 {
            return;
        }
        let index = crate::index(position / u64::from(DIGIT_BITS));
        let shifted = u128::from(mantissa) << (position % u64::from(DIGIT_BITS));
        let negative = bits >> 63 == 1;
        for (k, digit) in self.digits[index..index + 3].iter_mut().enumerate() {
            let piece = low_digit(shifted >> (32 * k));
            if negative {
                *digit -= piece;
            } else {
                *digit += piece;
            }
        }
        self.pending += 1;
        if self.pending == PENDING_LIMIT {
            carry(&mut self.digits);
            self.pending = 0;
        }
    }

    /// Adds every value that `other` holds.
    pub fn merge(&mut self, other: &Self) {
        let mut theirs = other.digits;
        carry(&mut theirs);
        carry(&mut self.digits);
        for (digit, their) in self.digits.iter_mut().zip(theirs) {
            *digit += their;
        }
        self.pending = 1;
        self.positive_infinity |= other.positive_infinity;
        self.negative_infinity |= other.negative_infinity;
        self.nan |= other.nan;
    }

    /// The sum, rounded to the nearest `f64`.
    #[must_use]
    #[expect(clippy::missing_panics_doc, reason = "every conversion is in range")]
    pub fn value(&self) -> f64 {
        match (self.nan, self.positive_infinity, self.negative_infinity) {
            (true, _, _) | (_, true, true) => return CANONICAL_NAN,
            (_, true, false) => return f64::INFINITY,
            (_, false, true) => return f64::NEG_INFINITY,
            (false, false, false) => {}
        }
        let mut digits = self.digits;
        carry(&mut digits);
        let negative = digits[DIGITS - 1] < 0;
        if negative {
            for digit in &mut digits {
                *digit = -*digit;
            }
            carry(&mut digits);
        }
        let Some(top) = digits.iter().rposition(|&d| d != 0) else {
            return 0.0;
        };
        // The top three digits hold at least 65 significant bits when there are digits
        // below them, so a sticky bit at bit 0 makes the one rounding of `as f64`
        // (to nearest, ties to even) round the whole sum correctly.
        let low = top.saturating_sub(2);
        let mut head = 0_u128;
        for &digit in digits[low..=top].iter().rev() {
            head = (head << DIGIT_BITS) | u128::from(digit.unsigned_abs());
        }
        if digits[..low].iter().any(|&d| d != 0) {
            head |= 1;
        }
        let exponent = LOWEST_EXPONENT
            + i32::try_from(low).expect("below 68") * i32::try_from(DIGIT_BITS).expect("32");
        let magnitude = scale(head as f64, exponent);
        if negative { -magnitude } else { magnitude }
    }
}

impl FromIterator<f64> for ExactSum {
    fn from_iter<I: IntoIterator<Item = f64>>(values: I) -> Self {
        let mut sum = Self::new();
        values.into_iter().for_each(|x| sum.add(x));
        sum
    }
}

/// The low 32 bits of `x`.
fn low_digit(x: u128) -> i64 {
    i64::try_from(x & 0xFFFF_FFFF).expect("32 bits")
}

/// Moves carries up, leaving every digit but the last in `0..2^32`. The value is
/// unchanged.
fn carry(digits: &mut [i64; DIGITS]) {
    for i in 0..DIGITS - 1 {
        let up = digits[i] >> DIGIT_BITS;
        digits[i] -= up << DIGIT_BITS;
        digits[i + 1] += up;
    }
}

/// `x · 2^exponent` for `exponent` in `-1074..=1006`. Each factor is a normal power of
/// two, so each product is exact unless it overflows; the caller guarantees that the
/// final value is representable or infinite.
fn scale(x: f64, exponent: i32) -> f64 {
    let half = exponent / 2;
    x * power_of_two(half) * power_of_two(exponent - half)
}

/// 2^`e` for `e` in `-1022..=1023`.
fn power_of_two(e: i32) -> f64 {
    f64::from_bits(u64::try_from(e + 1023).expect("normal exponent") << 52)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_keep_the_value() {
        let mut sum = ExactSum::new();
        let mut reference = ExactSum::new();
        for _ in 0..3 {
            sum.add(-f64::MAX);
            reference.add(-f64::MAX);
        }
        sum.pending = PENDING_LIMIT - 1;
        sum.add(-1.0);
        assert_eq!(sum.pending, 0, "the addition carried");
        reference.add(-1.0);
        assert_eq!(sum.value().to_bits(), reference.value().to_bits());
    }
}
