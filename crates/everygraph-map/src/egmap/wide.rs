// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact sums of integers and decimals of up to 32 bytes: the check of the measures
//! (§ 5.3) adds the amounts of up to 2^32 regions, of at most 76 digits each. The metadata
//! has the least and the largest of them as text.

/// The largest prime below 2^64: the checks compare sums of amounts with random weights
/// modulo it, so that two different ones agree with a chance of about 2^-64.
pub(super) const PRIME: u64 = u64::MAX - 58;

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

    pub(super) fn minus(self, other: Self) -> Self {
        let one = Self([1, 0, 0, 0, 0]);
        self.plus(Self(other.0.map(|w| !w))).plus(one)
    }

    fn is_negative(self) -> bool {
        self.0[4] >> 63 == 1
    }

    /// Its size, without its sign.
    fn size(self) -> Self {
        if self.is_negative() {
            Self::default().minus(self)
        } else {
            self
        }
    }

    /// The value modulo [`PRIME`], from 0.
    pub(super) fn residue(self) -> u64 {
        let words = self.size().0;
        let size = words.iter().rev().fold(0, |high: u64, &word| {
            let all = u128::from(high) << 64 | u128::from(word);
            low(all % u128::from(PRIME))
        });
        if self.is_negative() && size > 0 {
            PRIME - size
        } else {
            size
        }
    }

    /// The bytes of the value in two's complement, little-endian, if 32 hold it.
    fn bytes(self) -> Option<[u8; 32]> {
        let mut raw = [0; 40];
        for (b, word) in raw.as_chunks_mut::<8>().0.iter_mut().zip(self.0) {
            *b = word.to_le_bytes();
        }
        raw.first_chunk()
            .copied()
            .filter(|b| Self::signed(b) == self)
    }

    /// The decimal string `text` (§ 2.2) as the bytes of [`bytes`](Self::bytes): no leading
    /// zero, no sign before a zero, and within 32 bytes.
    pub(super) fn parse(text: &str) -> Option<[u8; 32]> {
        let digits = text.strip_prefix('-').unwrap_or(text);
        // 2^255 has 77 digits: no longer text is a value, and none wraps.
        let whole = (1..=77).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        if !whole || (digits.starts_with('0') && text != "0") {
            return None;
        }
        let size = digits.bytes().fold(Self::default(), |v, b| {
            v.ten_times().plus(Self([u64::from(b - b'0'), 0, 0, 0, 0]))
        });
        let negative = digits.len() < text.len();
        let value = if negative {
            Self::default().minus(size)
        } else {
            size
        };
        value.bytes()
    }

    /// The value in decimal, as [`parse`](Self::parse) reads it.
    pub(super) fn text(self) -> String {
        const GROUP: u64 = 10_u64.pow(19);
        let mut words = self.size().0;
        let mut groups = Vec::new();
        while groups.is_empty() || words != [0; 5] {
            let mut rest = 0;
            for word in words.iter_mut().rev() {
                let all = u128::from(rest) << 64 | u128::from(*word);
                *word = low(all / u128::from(GROUP));
                rest = low(all % u128::from(GROUP));
            }
            groups.push(rest);
        }
        let sign = if self.is_negative() { "-" } else { "" };
        let first = groups.pop().unwrap_or(0);
        let others: Vec<String> = groups.iter().rev().map(|g| format!("{g:019}")).collect();
        [sign, &first.to_string(), &others.concat()].concat()
    }

    /// Whether the value is above `other`.
    pub(super) fn above(self, other: Self) -> bool {
        other.minus(self).is_negative()
    }

    /// Ten to the power of `digits`, at most 76.
    pub(super) fn ten_to(digits: u32) -> Self {
        (0..digits).fold(Self([1, 0, 0, 0, 0]), |power, _| power.ten_times())
    }

    fn ten_times(self) -> Self {
        // 8 times and 2 times.
        let two = self.plus(self);
        let four = two.plus(two);
        four.plus(four).plus(two)
    }

    /// Whether the value without its sign is below `limit`.
    pub(super) fn within(self, limit: Self) -> bool {
        limit.above(self.size())
    }
}

/// `value`, which the caller has below 2^64.
pub(super) fn low(value: u128) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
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

    /// The text and the residue against `i128`, and at the ends of 32 bytes.
    #[test]
    fn a_value_has_the_text_and_the_residue_of_i128() {
        let ten = 10_i128;
        let near = [
            0,
            1,
            9,
            10,
            ten.pow(19) - 1,
            ten.pow(19),
            ten.pow(19) + 7,
            ten.pow(38) - 1,
            ten.pow(38),
            PRIME.into(),
            i128::from(PRIME) + 1,
            i128::from(PRIME) * 3 + 5,
            i128::MAX,
        ];
        for v in near.into_iter().flat_map(|v| [v, -v]) {
            let wide = Wide::signed(&v.to_le_bytes());
            assert_eq!(wide.text(), v.to_string());
            assert_eq!(Wide::parse(&v.to_string()), wide.bytes(), "{v}");
            let residue = v.rem_euclid(PRIME.into());
            assert_eq!(i128::from(wide.residue()), residue, "{v}");
        }
        let mut most = [0xFF; 32];
        most[31] = 0x7F;
        let least = most.map(|b| !b);
        for end in [most, least] {
            assert_eq!(Wide::parse(&Wide::signed(&end).text()), Some(end));
        }
        // 2^255, and what is below −2^255.
        let past = "57896044618658097711785492504343953926634992332820282019728792003956564819968";
        assert_eq!(Wide::parse(past), None);
        assert_eq!(Wide::parse(&format!("-{past}")), Some(least));
        assert_eq!(Wide::parse(&format!("-{}9", &past[..76])), None);
        for not in [
            "",
            "-",
            "-0",
            "00",
            "01",
            "+1",
            "1.0",
            " 1",
            &"9".repeat(78),
        ] {
            assert_eq!(Wide::parse(not), None, "{not:?}");
        }
    }
}
