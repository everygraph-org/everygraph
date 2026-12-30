// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The statistics of a region in a layer of numbers (§ 5.6): how many values, their sum, the
//! least, the largest and the spread. They are kept exactly while values and parts are added, so
//! no order of them shows in what is stored.

use everygraph_core::index;

use super::Element;
use super::sums::{plus, plus_float, plus_product, rounded, split, spread};
use super::wide::Wide;

/// The bytes of a value or of a statistic, and zeros after them.
pub(crate) type Value = [u8; 32];

/// The value whose bytes `bytes` start with.
pub(crate) fn value_of(bytes: &[u8]) -> Value {
    let mut value = [0; 32];
    value[..bytes.len()].copy_from_slice(bytes);
    value
}

/// How the values of a layer are added up.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Adding {
    element: Element,
    /// Of floats, the least exponent that [`split`] gives of one that is not 0: the sums are in
    /// units of it, and those of integers in units of 1.
    lowest: Option<u32>,
    /// The words of a sum, and of a sum of squares.
    sum: usize,
    squares: usize,
}

/// Some values.
#[derive(Clone, Debug)]
pub(crate) struct Tally {
    pub(crate) count: u64,
    /// The least and the largest, `None` before the first.
    ends: Option<(Value, Value)>,
    /// The sum of the values, then that of their squares.
    words: Vec<u64>,
}

/// The statistics that a map stores of some values, each in the type of its array.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Statistics {
    pub(crate) sum: Value,
    pub(crate) least: Value,
    pub(crate) most: Value,
    pub(crate) m2: Value,
}

impl Adding {
    /// That of values of the type `element`; of floats, those whose exponents by [`split`] are
    /// from `exponents.0` to `exponents.1`.
    pub(crate) fn new(element: Element, exponents: (u32, u32)) -> Self {
        let is_float = element.is_float();
        let bits = if is_float {
            53 + exponents.1 - exponents.0
        } else {
            u8::BITS * u32::try_from(element.width()).unwrap_or(0)
        };
        // Fewer than 2^32 values are added, and a sum has a sign.
        let words = |bits: u32| index(u64::from(bits.div_ceil(u64::BITS)));
        Self {
            element,
            lowest: is_float.then_some(exponents.0),
            sum: words(bits + 33),
            squares: words(2 * bits + 32),
        }
    }

    /// That of any values of the type `element`.
    pub(crate) fn any(element: Element) -> Self {
        Self::new(element, (0, split(f64::MAX).1))
    }

    /// The bytes of a [`Tally`], with what the allocator adds.
    pub(crate) fn bytes(&self) -> usize {
        size_of::<Tally>() + 8 * (self.sum + self.squares) + 16
    }

    /// No value.
    pub(crate) fn none(&self) -> Tally {
        Tally {
            count: 0,
            ends: None,
            words: std::iter::repeat_n(0, self.sum + self.squares).collect(),
        }
    }

    /// Adds the value whose bytes are `bytes` to `tally`.
    pub(crate) fn add(&self, tally: &mut Tally, bytes: &[u8]) {
        tally.count += 1;
        let value = value_of(bytes);
        self.widen(&mut tally.ends, (value, value));
        let (sum, squares) = tally.words.split_at_mut(self.sum);
        if let Some((x, lowest)) = self.element.float(bytes).zip(self.lowest) {
            plus_float(sum, x, lowest);
            let (mantissa, exponent, _) = split(x);
            if mantissa > 0 {
                let shift = 2 * (exponent - lowest);
                let mut square = [0; 2];
                plus_product(&mut square, &[mantissa], &[mantissa]);
                let mut shifted = [0; 3];
                plus_product(&mut shifted, &square, &[1 << (shift % u64::BITS)]);
                let at = index(u64::from(shift / u64::BITS));
                plus(&mut squares[at..], &shifted, 0);
            }
        } else {
            let x = self.element.integer(bytes);
            let (words, size) = (x.words(), x.size());
            plus(sum, words, if x.is_negative() { u64::MAX } else { 0 });
            let size = &size.words()[..self.element.width().div_ceil(8)];
            plus_product(squares, size, size);
        }
    }

    /// Adds the values of `part` to `tally`.
    pub(crate) fn join(&self, tally: &mut Tally, part: &Tally) {
        tally.count += part.count;
        if let Some(ends) = part.ends {
            self.widen(&mut tally.ends, ends);
        }
        let (sum, squares) = tally.words.split_at_mut(self.sum);
        let (of_part, squares_of_part) = part.words.split_at(self.sum);
        plus(sum, of_part, 0);
        plus(squares, squares_of_part, 0);
    }

    fn widen(&self, ends: &mut Option<(Value, Value)>, (least, most): (Value, Value)) {
        let ends = ends.get_or_insert((least, most));
        if self.element.above(&ends.0, &least) {
            ends.0 = least;
        }
        if self.element.above(&most, &ends.1) {
            ends.1 = most;
        }
    }

    /// What a map stores of `tally`; `None` when a statistic does not fit its type.
    pub(crate) fn statistics(&self, tally: &Tally) -> Option<Statistics> {
        let (least, most) = tally.ends.unwrap_or_default();
        let (sum, squares) = tally.words.split_at(self.sum);
        let m2 = spread(tally.count, sum, squares, self.lowest)?;
        let sum = match self.lowest {
            Some(lowest) => value_of(&rounded(sum, lowest)?.to_le_bytes()),
            None => Wide::of_words(sum).bytes()?,
        };
        let element = self.element.sum();
        let sum = value_of(&sum[..element.width()]);
        let fits = element.refuses(&sum[..element.width()]).is_none();
        fits.then_some(Statistics {
            sum,
            least,
            most,
            m2: value_of(&m2.to_le_bytes()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(x: i64) -> Value {
        Wide::signed(&x.to_le_bytes()).bytes().unwrap_or_default()
    }

    /// The values of a layer in any order, and in parts, have one tally; and its room is enough for
    /// 2^32 of the largest.
    #[test]
    fn a_tally_does_not_depend_on_the_parts() {
        let of = |adding: &Adding, some: &[Value], width: usize| {
            let mut tally = adding.none();
            some.iter()
                .for_each(|v| adding.add(&mut tally, &v[..width]));
            tally
        };
        let floats = [1e300, -3.5, 5e-324, -1e300, 0.0, 0.1, 1e-300, 2.5e11];
        let of_floats = floats.map(|x: f64| value_of(&x.to_le_bytes()));
        let of_decimals = [7, -(1 << 40), 1 << 62, 0, -1, 3, 9, -9].map(wide);
        for (element, some) in [(Element::F64, of_floats), (Element::I256, of_decimals)] {
            let adding = Adding::any(element);
            let width = element.width();
            let whole = of(&adding, &some, width);
            let expected = adding.statistics(&whole);
            for cut in 0..=some.len() {
                let (a, b) = some.split_at(cut);
                let mut tally = of(&adding, b, width);
                adding.join(&mut tally, &of(&adding, a, width));
                assert_eq!(tally.words, whole.words);
                assert_eq!((tally.count, adding.statistics(&tally)), (8, expected));
            }
        }
        let empty = Adding::any(Element::F32);
        let none = empty.statistics(&empty.none());
        assert_eq!(none, Some(Statistics::default()));
    }

    /// The largest values that a layer can have, 2^32 − 1 times, do not pass the words of their
    /// sums: doubled 31 times and once more less one.
    #[test]
    fn the_largest_sums_have_room() {
        let ten = |digits| Wide::ten_to(digits).minus(Wide::of_words(&[1, 0]));
        let most = |element: Element| match element {
            Element::F32 => value_of(&f32::MAX.to_le_bytes()),
            Element::F64 => value_of(&1e150_f64.to_le_bytes()),
            Element::I128 => ten(38).bytes().unwrap(),
            Element::I256 => ten(66).bytes().unwrap(),
            _ => value_of(&u64::MAX.to_le_bytes()[..element.width()]),
        };
        for element in [
            Element::U8,
            Element::U16,
            Element::U32,
            Element::U64,
            Element::F32,
            Element::F64,
            Element::I128,
            Element::I256,
        ] {
            let value = &most(element)[..element.width()];
            let exponents = element.float(value).map_or((0, 0), |x| {
                let exponent = split(x).1;
                (exponent, exponent)
            });
            let adding = Adding::new(element, exponents);
            let mut one = adding.none();
            adding.add(&mut one, value);
            let mut all = one.clone();
            for _ in 0..31 {
                let half = all.clone();
                adding.join(&mut all, &half);
                adding.join(&mut all, &one);
            }
            assert_eq!(all.count, u64::from(u32::MAX));
            // All are the same: the sum is a multiple of one, and nothing is left of the spread.
            let found = adding.statistics(&all).unwrap();
            assert_eq!(found.m2, Value::default(), "{element:?}");
            assert_eq!(found.least, value_of(value), "{element:?}");
            if element.is_float() {
                let sum = f64::from_le_bytes(*found.sum.first_chunk().unwrap());
                let x = element.float(value).unwrap();
                assert_eq!(sum, x * f64::from(u32::MAX), "{element:?}");
            } else {
                let times = (0..32).fold(element.integer(value), |sum, _| sum.plus(sum));
                let sum = Wide::signed(&found.sum[..element.sum().width()]);
                assert_eq!(sum, times.minus(element.integer(value)), "{element:?}");
            }
        }
    }
}
