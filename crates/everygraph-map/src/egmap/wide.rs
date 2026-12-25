// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact sums of integers and decimals of up to 32 bytes: the check of the measures
//! (§ 5.3) adds the amounts of up to 2^32 regions, of at most 76 digits each.

/// An integer in two's complement of 320 bits, the least significant word first. Every
/// amount of a map is below 2^253 in size, so 2^64 of them add up without a wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Wide([u64; 5]);

impl Wide {
    /// The value of `bytes`, little-endian in two's complement, at most 32 of them.
    pub(super) fn signed(bytes: &[u8]) -> Self {
        let negative = bytes.last().is_some_and(|b| b & 0x80 != 0);
        Self::extended(bytes, if negative { 0xFF } else { 0 })
    }

    /// The value of `bytes`, little-endian without a sign, at most 32 of them.
    pub(super) fn unsigned(bytes: &[u8]) -> Self {
        Self::extended(bytes, 0)
    }

    fn extended(bytes: &[u8], fill: u8) -> Self {
        let mut raw = [fill; 40];
        raw[..bytes.len()].copy_from_slice(bytes);
        let mut words = [0; 5];
        for (word, b) in words.iter_mut().zip(raw.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*b);
        }
        Self(words)
    }

    /// The sum, modulo 2^320.
    pub(super) fn plus(self, other: Self) -> Self {
        let mut carry = false;
        let mut words = self.0;
        for (a, b) in words.iter_mut().zip(other.0) {
            let (sum, first) = a.overflowing_add(b);
            let (sum, second) = sum.overflowing_add(u64::from(carry));
            *a = sum;
            carry = first || second;
        }
        Self(words)
    }

    fn minus(self, other: Self) -> Self {
        let one = Self([1, 0, 0, 0, 0]);
        self.plus(Self(other.0.map(|w| !w))).plus(one)
    }

    fn is_negative(self) -> bool {
        self.0[4] >> 63 == 1
    }

    /// Whether the value is above `other`.
    pub(super) fn above(self, other: Self) -> bool {
        other.minus(self).is_negative()
    }

    /// Ten to the power of `digits`, at most 76.
    pub(super) fn ten_to(digits: u32) -> Self {
        let mut power = Self([1, 0, 0, 0, 0]);
        for _ in 0..digits {
            // Ten times: 8 times and 2 times.
            let two = power.plus(power);
            let four = two.plus(two);
            power = four.plus(four).plus(two);
        }
        power
    }

    /// Whether the value without its sign is below `limit`.
    pub(super) fn within(self, limit: Self) -> bool {
        limit.above(if self.is_negative() {
            Self::default().minus(self)
        } else {
            self
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_signs_and_digits_are_those_of_i128() {
        let wide = |v: i128| Wide::signed(&v.to_le_bytes());
        let values = [
            0,
            1,
            -1,
            i128::from(u64::MAX),
            -i128::from(u64::MAX),
            10_i128.pow(37),
            10_i128.pow(38) - 1,
            1 - 10_i128.pow(38),
            10_i128.pow(38),
            -(10_i128.pow(38)),
        ];
        for a in values {
            for b in values {
                if let Some(sum) = a.checked_add(b) {
                    assert_eq!(wide(a).plus(wide(b)), wide(sum), "{a} + {b}");
                }
                assert_eq!(wide(a).above(wide(b)), a > b, "{a} > {b}");
            }
            for digits in [37, 38] {
                assert_eq!(
                    wide(a).within(Wide::ten_to(digits)),
                    a.unsigned_abs() < 10_u128.pow(digits),
                    "{a}"
                );
            }
        }
        assert_eq!(Wide::unsigned(&[0xFF; 8]), wide(i128::from(u64::MAX)));
        // Past 32 bytes: the largest sum of 2^32 amounts keeps its sign.
        let mut most = [0xFF; 32];
        most[31] = 0x7F;
        let mut sum = Wide::signed(&most);
        for _ in 0..32 {
            sum = sum.plus(sum);
        }
        assert!(sum.above(Wide::signed(&most)));
    }
}
