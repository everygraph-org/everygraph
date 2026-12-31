// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whether a weight keeps the digits that its number is written with.
//!
//! A weight is a 64-bit float, which is seldom the very number of a table: none is 0.1. It is the
//! same number to a person as long as it comes back as it was, that is, written again with as many
//! digits. So 0.1 is kept, and 9007199254740993 is not.

/// The digits that every number comes back with, unless it is as near to 0 as a float can be, or above
/// the largest.
const KEPT: usize = 15;

/// The most digits that a float has.
const MOST: usize = 767;

/// The most digits that 128 bits hold.
const IN_BITS: usize = 38;

/// The powers of 5 that 128 bits hold.
const FIVES: [u128; 56] = {
    let mut powers = [1; 56];
    let mut n = 1;
    while n < powers.len() {
        powers[n] = 5 * powers[n - 1];
        n += 1;
    }
    powers
};

/// Whether `written`, a number read as the weight `value`, has more digits than that keeps. The zeros
/// after its last digit are none of them: `1.10` is kept as `1.1` is. Where the float is halfway between
/// two numbers of so many digits, programs write either, and each is kept.
pub(super) fn is_rounded(written: &[u8], value: f64) -> bool {
    let is_in_range = (f64::MIN_POSITIVE..=f64::MAX).contains(&value.abs());
    let kept = if is_in_range { KEPT } else { 0 };
    if written.len() <= kept {
        return false;
    }
    let end = written.iter().position(|c| matches!(c, b'e' | b'E'));
    let (number, exponent) = written.split_at(end.unwrap_or(written.len()));
    let counts = |c: &u8| matches!(c, b'1'..=b'9');
    let Some(first) = number.iter().position(counts) else {
        return false;
    };
    let last = number.iter().rposition(counts).unwrap_or(first);
    let digits = number[first..=last].iter().filter(|c| c.is_ascii_digit());
    let digits = digits.map(|c| c - b'0');
    let (mut count, mut bits) = (0, 0_u128);
    for digit in digits.clone() {
        count += 1;
        bits = bits.wrapping_mul(10).wrapping_add(digit.into());
    }
    if count <= kept {
        return false;
    }
    if count <= IN_BITS {
        let point = number.iter().position(|&c| c == b'.');
        let place = place_of(last, point.unwrap_or(number.len()), exponent);
        if let Some(is_nearest) = place.and_then(|place| is_nearest(bits, place, value)) {
            return !is_nearest;
        }
    }
    if count > MOST || value.is_infinite() {
        return true;
    }
    let digits: Vec<u8> = digits.collect();
    if digits == first_digits(value, count) {
        return false;
    }
    // Halfway that is the one with an even last digit, and the other has an odd one.
    let mut other = first_digits(value, count + 1);
    let is_halfway = other.pop() == Some(5);
    other[count - 1] |= 1;
    let is_other = is_halfway && digits == other;
    // All the digits of a float take long: they are for the few that may be halfway.
    !(is_other && (first_digits(value, MOST).iter().skip(count + 1)).all(|&digit| digit == 0))
}

/// The first `count` digits of `value`, rounded once.
fn first_digits(value: f64, count: usize) -> Vec<u8> {
    let written = format!("{:.*e}", count - 1, value.abs());
    let digits = written.bytes().filter(u8::is_ascii_digit);
    digits.map(|c| c - b'0').take(count).collect()
}

/// The power of 10 that the digit at `at` of a number counts, with its point at `point`.
fn place_of(at: usize, point: usize, exponent: &[u8]) -> Option<i32> {
    let exponent: i32 = match exponent {
        [] => 0,
        [_, exponent @ ..] => std::str::from_utf8(exponent).ok()?.parse().ok()?,
    };
    let (at, point) = (i32::try_from(at).ok()?, i32::try_from(point).ok()?);
    exponent.checked_add(point - at - i32::from(at < point))
}

/// Whether no number with its last digit at the power `place` of 10 is nearer to `value` than the one
/// that has these `digits`. `None` where 128 bits do not hold the three: always near 0.
fn is_nearest(digits: u128, place: i32, value: f64) -> Option<bool> {
    let bits = value.abs().to_bits();
    let mantissa = bits & ((1 << 52) - 1) | 1 << 52;
    let zeros = mantissa.trailing_zeros();
    let power = i32::try_from((bits >> 52) + u64::from(zeros)).ok()? - 1075;
    // Each number is in units of the lower of the two powers of 2, with no power of 5 below 1.
    let (fives, unit) = (place.unsigned_abs(), power.min(place));
    let in_units = |n: u128, fives, power: i32| {
        let n = n.checked_mul(*FIVES.get(usize::try_from(fives).ok()?)?)?;
        let twos = (power - unit).unsigned_abs();
        (n.leading_zeros() >= twos).then(|| n << twos)
    };
    let (of_step, of_value) = if place < 0 { (0, fives) } else { (fives, 0) };
    let step = in_units(1, of_step, place)?;
    let given = digits.checked_mul(step)?;
    let kept = in_units((mantissa >> zeros).into(), of_value, power)?;
    Some(kept.abs_diff(given).checked_mul(2)? <= step)
}

/// Whether the integer of this magnitude has more digits than a weight keeps.
#[expect(clippy::cast_precision_loss, reason = "the question")]
pub(crate) fn is_rounded_integer(magnitude: u64) -> bool {
    // A float holds every integer up to this one.
    magnitude > 1 << 53 && is_rounded(magnitude.to_string().as_bytes(), magnitude as f64)
}
