// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exact sums of the values of a column, in many cells at once.
//!
//! A cell is an integer of `width` 64-bit words in two's complement, a multiple of the
//! column's unit: 1 for integers and decimals, and for floats the lowest bit of any value
//! of the column. The width comes from the column's type, or from the exponents of its
//! floats, and from the number of values, so that no sum overflows a cell: a float64
//! column takes 2 to 34 words, most often 2. Threads add to the cells in any order: an
//! addition moves its carry up word by word, and every order gives the same integer.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU64};

use everygraph_core::{ByteSource, ExactSum, Memory, NodeArray, index, le, par};
use everygraph_format::columns::ColumnType;
use everygraph_format::container::Container;

use super::read::Rows;
use super::store::invalid;
use crate::array::{GRAIN, Whole, array, settled};
use crate::hierarchy::HierarchyError;
use crate::weights::power_of_two;

/// The type of an amount (`docs/spec/egmap.md` § 5.3): that of the reported sum of the
/// values it adds up (`docs/spec/graph-semantics.md` § 4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmountType {
    /// A count, in one word.
    Uint64,
    /// The sum of integers (scale 0) or of decimals of at most 26 digits: an integer of
    /// two words, times `10^-scale`.
    Decimal128 {
        /// The scale of the column.
        scale: i8,
    },
    /// The sum of any other decimals: an integer of four words, times `10^-scale`.
    Decimal256 {
        /// The scale of the column.
        scale: i8,
    },
    /// The exact sum of floats, rounded once: the bits of a binary64 value.
    Float64,
}

impl AmountType {
    /// The type of a sum of values of type `ty`, which are sums already or not
    /// (`docs/spec/eg-columns.md` § 6); `None` for a type that has no sum.
    fn of(ty: ColumnType, summed: bool) -> Option<Self> {
        Some(match ty {
            ColumnType::Int8
            | ColumnType::Int16
            | ColumnType::Int32
            | ColumnType::Int64
            | ColumnType::UInt8
            | ColumnType::UInt16
            | ColumnType::UInt32
            | ColumnType::UInt64 => Self::Decimal128 { scale: 0 },
            ColumnType::Decimal128 { precision, scale } if summed || precision <= 26 => {
                Self::Decimal128 { scale }
            }
            ColumnType::Decimal128 { scale, .. } | ColumnType::Decimal256 { scale, .. } => {
                Self::Decimal256 { scale }
            }
            ColumnType::Float32 | ColumnType::Float64 => Self::Float64,
            _ => return None,
        })
    }

    /// The words of an amount.
    #[must_use]
    pub fn words(self) -> usize {
        match self {
            Self::Uint64 | Self::Float64 => 1,
            Self::Decimal128 { .. } => 2,
            Self::Decimal256 { .. } => 4,
        }
    }

    /// Its code and its scale in a file.
    pub(super) fn code(self) -> [u64; 2] {
        let (code, scale) = match self {
            Self::Uint64 => (0, 0),
            Self::Decimal128 { scale } => (1, scale),
            Self::Decimal256 { scale } => (2, scale),
            Self::Float64 => (3, 0),
        };
        [code, i64::from(scale).cast_unsigned()]
    }

    /// The type of `code`; `None` when no type has it.
    pub(super) fn decode([code, scale]: [u64; 2]) -> Option<Self> {
        let scale = i8::try_from(scale.cast_signed()).ok()?;
        match (code, scale) {
            (0, 0) => Some(Self::Uint64),
            (1, _) => Some(Self::Decimal128 { scale }),
            (2, _) => Some(Self::Decimal256 { scale }),
            (3, 0) => Some(Self::Float64),
            _ => None,
        }
    }
}

/// A value as a multiple of the unit of its cells: `±Σ words[i] · 2^(64·(at + i))`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Value {
    negative: bool,
    at: usize,
    words: [u64; 4],
}

impl Value {
    /// `x` units.
    pub(super) fn count(x: u64) -> Self {
        Self {
            negative: false,
            at: 0,
            words: [x, 0, 0, 0],
        }
    }
}

/// `2^-1074`, the unit of every float.
const LOWEST: i32 = -1074;

/// The integer `m` below 2^53 and the exponent `e ≥ 0` with `|x| = m · 2^(e - 1074)`, for
/// a finite `x`.
fn split(x: f64) -> (u64, u32) {
    let bits = x.to_bits();
    let exponent = u32::try_from(bits >> 52 & 0x7ff).unwrap_or(0);
    let fraction = bits & ((1 << 52) - 1);
    match exponent {
        0 => (fraction, 0),
        e => (fraction | 1 << 52, e - 1),
    }
}

/// How the bytes of a value are read.
#[derive(Clone, Copy, Debug)]
enum Form {
    Unsigned,
    Signed,
    /// Floats of which none is below `2^(lowest - 1074)`.
    Float {
        lowest: u32,
    },
}

/// The values of a column, one a row; a null row is 0, as it is stored.
#[derive(Debug)]
pub(super) struct Numbers<'f> {
    rows: Rows<'f>,
    form: Form,
    /// The type of their sums.
    pub(super) ty: AmountType,
    /// The words of a cell that holds any sum of its values.
    pub(super) width: usize,
}

impl<'f> Numbers<'f> {
    /// Column `column` of `scope`, of a file in memory, whose values are sums already or
    /// not.
    pub(super) fn open<S: ByteSource>(
        file: &'f Container<S>,
        scope: &str,
        column: &str,
        summed: bool,
    ) -> Result<Self, HierarchyError> {
        let rows = Rows::open(file, scope, column)?;
        let of = rows.layout.ty();
        let ty = AmountType::of(of, summed).ok_or_else(|| {
            HierarchyError::Invalid(format!("the column {column} holds no numbers to add up"))
        })?;
        let mut numbers = Self {
            rows,
            form: match of {
                ColumnType::UInt8
                | ColumnType::UInt16
                | ColumnType::UInt32
                | ColumnType::UInt64 => Form::Unsigned,
                ColumnType::Float32 | ColumnType::Float64 => Form::Float { lowest: 0 },
                _ => Form::Signed,
            },
            ty,
            width: 0,
        };
        let mut bits = 8 * u32::try_from(of.width()).unwrap_or(0);
        if matches!(numbers.form, Form::Float { .. }) {
            let (lowest, highest) = numbers.exponents().ok_or_else(|| {
                HierarchyError::Invalid(format!(
                    "the column {column} holds a value that is not finite: it has no sum"
                ))
            })?;
            numbers.form = Form::Float { lowest };
            bits = 53 + highest - lowest;
        }
        // The bits of the largest value, of the number of values, and a sign.
        let count = u64::BITS - numbers.len().leading_zeros();
        numbers.width = (bits + count + 1).div_ceil(u64::BITS) as usize;
        Ok(numbers)
    }

    /// The least and the greatest exponent (as [`split`]) of a value that is not 0; `None`
    /// when a value is not finite.
    fn exponents(&self) -> Option<(u32, u32)> {
        let rows = index(self.len());
        let parts = par::map_ranges(rows, GRAIN, |r| {
            r.map(|row| self.rows.float(row as u64))
                .filter(|&x| x != 0.0)
                .try_fold((u32::MAX, 0), |(lo, hi), x| {
                    let e = split(x).1;
                    x.is_finite().then_some((e.min(lo), e.max(hi)))
                })
        });
        let (lo, hi) = parts.into_iter().try_fold((u32::MAX, 0), |a, b| {
            b.map(|b| (a.0.min(b.0), a.1.max(b.1)))
        })?;
        Some((lo.min(hi), hi))
    }

    /// The value of row `row`.
    pub(super) fn get(&self, row: u64) -> Value {
        if let Form::Float { lowest } = self.form {
            let x = self.rows.float(row);
            let (mantissa, exponent) = split(x);
            if mantissa == 0 {
                return Value::count(0);
            }
            let shift = exponent - lowest;
            let wide = u128::from(mantissa) << (shift % u64::BITS);
            let [low, high] = [wide, wide >> 64].map(low_word);
            return Value {
                negative: x < 0.0,
                at: (shift / u64::BITS) as usize,
                words: [low, high, 0, 0],
            };
        }
        let signed = matches!(self.form, Form::Signed);
        let (bytes, negative) = self.rows.integer::<32>(row, signed);
        let mut words = [0, 8, 16, 24].map(|at| u64::from_le_bytes(le::array(&bytes, at)));
        if negative {
            negate(&mut words);
        }
        Value {
            negative,
            at: 0,
            words,
        }
    }

    /// The number of its values.
    pub(super) fn len(&self) -> u64 {
        self.rows.layout.rows()
    }

    /// The exponent of the unit of its values.
    pub(super) fn unit(&self) -> i32 {
        match self.form {
            Form::Float { lowest } => LOWEST + i32::try_from(lowest).unwrap_or(0),
            _ => 0,
        }
    }
}

/// Adds `x` to `to`, or takes it away, modulo `2^(64·to.len())`.
fn plus(to: &mut [u64], x: &[u64], take: bool) {
    let step = if take {
        u64::overflowing_sub
    } else {
        u64::overflowing_add
    };
    let mut carry = false;
    for (i, t) in to.iter_mut().enumerate() {
        let (sum, over) = step(*t, x.get(i).copied().unwrap_or(0));
        let (sum, again) = step(sum, u64::from(carry));
        (*t, carry) = (sum, over || again);
    }
}

/// `-x`, in two's complement.
fn negate(x: &mut [u64]) {
    let mut carry = true;
    for w in x {
        let (sum, over) = (!*w).overflowing_add(u64::from(carry));
        (*w, carry) = (sum, over);
    }
}

/// Cells that threads add to.
#[derive(Debug)]
pub(super) struct Cells {
    width: usize,
    of: NodeArray<AtomicU64>,
}

impl Cells {
    /// `len` cells of 0, of `width` words.
    pub(super) fn new(memory: &Memory, len: usize, width: usize) -> Result<Self, HierarchyError> {
        let len = len
            .checked_mul(width)
            .ok_or_else(|| invalid("too many amounts"))?;
        Ok(Self {
            width,
            of: array(memory, "map amounts", len, |_| AtomicU64::new(0))?,
        })
    }

    /// Adds `x` to cell `cell`.
    pub(super) fn add(&self, cell: usize, x: &Value) {
        let words = &self.of.whole()[cell * self.width..][..self.width];
        let mut carry = false;
        for (i, word) in words[x.at..].iter().enumerate() {
            let add = x.words.get(i).copied().unwrap_or(0);
            if i >= x.words.len() && !carry {
                return;
            }
            // When `add` and its carry overflow, they add 0 here and carry on.
            let (add, over) = add.overflowing_add(u64::from(carry));
            carry = over;
            if add == 0 {
                continue;
            }
            carry |= if x.negative {
                word.fetch_sub(add, Relaxed) < add
            } else {
                word.fetch_add(add, Relaxed).checked_add(add).is_none()
            };
        }
    }

    /// The sums, once every thread is done.
    pub(super) fn sums(self, memory: &Memory) -> Result<Sums, HierarchyError> {
        Ok(Sums {
            width: self.width,
            of: settled(memory, "map amounts", &self.of, |x| x.load(Relaxed))?,
        })
    }
}

/// The sums of cells.
#[derive(Debug)]
pub(super) struct Sums {
    width: usize,
    of: NodeArray<u64>,
}

impl Sums {
    pub(super) fn len(&self) -> usize {
        self.of.len() / self.width
    }

    pub(super) fn get(&self, cell: usize) -> &[u64] {
        &self.of.whole()[cell * self.width..][..self.width]
    }

    /// Adds `x` to cell `cell`, or takes it away.
    pub(super) fn plus(&mut self, cell: usize, x: &[u64], take: bool) {
        let width = self.width;
        plus(&mut self.of.whole_mut()[cell * width..][..width], x, take);
    }

    /// Adds cell `from` to cell `to`, which is before it.
    pub(super) fn lift(&mut self, from: usize, to: usize) {
        let width = self.width;
        let (before, after) = self.of.whole_mut().split_at_mut(from * width);
        plus(&mut before[to * width..][..width], &after[..width], false);
    }

    /// The sums as amounts of type `ty`, of values whose unit is `2^unit`; `None` when one
    /// is past its type.
    pub(super) fn amounts(
        &self,
        memory: &Memory,
        ty: AmountType,
        unit: i32,
    ) -> Result<Option<NodeArray<u64>>, HierarchyError> {
        let words = ty.words();
        let mut out = array(memory, "map amounts", self.len() * words, |_| 0_u64)?;
        let past = AtomicBool::new(false);
        // A chunk holds whole amounts: their words divide the grain.
        par::for_each_chunk_mut(out.whole_mut(), GRAIN, |first, chunk| {
            for (cell, out) in (first / words..).zip(chunk.chunks_exact_mut(words)) {
                match amount(self.get(cell), ty, unit) {
                    Some(amount) => out.copy_from_slice(&amount[..words]),
                    None => past.store(true, Relaxed),
                }
            }
        });
        if past.into_inner() {
            return Ok(None);
        }
        Ok(Some(out))
    }
}

/// The words of `sum` as an amount of type `ty`, times `2^unit` for a float; `None` when
/// it is past the type.
fn amount(sum: &[u64], ty: AmountType, unit: i32) -> Option<[u64; 4]> {
    let negative = sum[sum.len() - 1] >> 63 == 1;
    let mut magnitude = [0_u64; 40];
    let magnitude = &mut magnitude[..sum.len()];
    magnitude.copy_from_slice(sum);
    if negative {
        negate(magnitude);
    }
    let digits = match ty {
        AmountType::Float64 => {
            let x = rounded(magnitude, unit);
            let x = if negative { -x } else { x };
            return x.is_finite().then_some([x.to_bits(), 0, 0, 0]);
        }
        AmountType::Uint64 => {
            let fits = !negative && magnitude[1..].iter().all(|&w| w == 0);
            return fits.then_some([magnitude[0], 0, 0, 0]);
        }
        AmountType::Decimal128 { .. } => 38,
        AmountType::Decimal256 { .. } => 76,
    };
    let bound = power_of_ten(digits);
    let word = |of: &[u64], i: usize| of.get(i).copied().unwrap_or(0);
    let top = magnitude.len().max(bound.len());
    let differs = (0..top)
        .rev()
        .find(|&i| word(magnitude, i) != word(&bound, i))?;
    if word(magnitude, differs) > word(&bound, differs) {
        return None;
    }
    let mut out = [0; 4];
    for (i, o) in out.iter_mut().enumerate() {
        *o = word(magnitude, i);
    }
    if negative {
        negate(&mut out);
    }
    Some(out)
}

/// The low 64 bits of `x`.
fn low_word(x: u128) -> u64 {
    u64::try_from(x & u128::from(u64::MAX)).unwrap_or(0)
}

/// `10^digits`, for at most 77 digits.
fn power_of_ten(digits: u32) -> [u64; 4] {
    let mut out = [1, 0, 0, 0];
    for _ in 0..digits {
        let mut carry = 0;
        for w in &mut out {
            let x = u128::from(*w) * 10 + carry;
            *w = low_word(x);
            carry = x >> 64;
        }
    }
    out
}

/// `magnitude · 2^unit`, rounded once; infinite past the largest float.
fn rounded(magnitude: &[u64], unit: i32) -> f64 {
    let mut sum = ExactSum::new();
    for (i, w) in (0..).zip(magnitude) {
        for (half, at) in [(w & 0xffff_ffff, 0), (w >> 32, 32)] {
            if half != 0 {
                // Exact: `half` has 32 bits and its lowest is not below 2^-1074.
                sum.add(scaled(half as f64, unit + 64 * i + at));
            }
        }
    }
    sum.value()
}

/// `x · 2^e`, for an `x` of at least 1 and `e` of -1074 at least. Each half is a normal
/// power of two, so the product is exact.
fn scaled(x: f64, e: i32) -> f64 {
    x * power_of_two(e / 2) * power_of_two(e - e / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A carry that comes to a word of all ones adds nothing there and goes on.
    #[test]
    fn a_carry_passes_a_full_word_in_both_directions() {
        let memory = Memory::unlimited();
        let cells = Cells::new(&memory, 2, 3).unwrap();
        let ones = |negative| Value {
            negative,
            at: 0,
            words: [u64::MAX, u64::MAX, 0, 0],
        };
        cells.add(0, &Value::count(1));
        cells.add(0, &ones(false));
        cells.add(1, &ones(true));
        let sums = cells.sums(&memory).unwrap();
        assert_eq!(sums.get(0), [0, 0, 1], "2^128");
        assert_eq!(sums.get(1), [1, 0, u64::MAX], "1 - 2^128");
    }

    /// The amounts are made in chunks of [`GRAIN`] words.
    #[test]
    fn every_cell_has_its_own_amount_whatever_chunk_it_is_in() {
        let memory = Memory::unlimited();
        let len = 2 * GRAIN.get() + 5;
        let cells = Cells::new(&memory, len, 3).unwrap();
        for i in 0..len {
            cells.add(i, &Value::count(i as u64));
        }
        let sums = cells.sums(&memory).unwrap();
        for ty in [
            AmountType::Uint64,
            AmountType::Decimal128 { scale: 0 },
            AmountType::Decimal256 { scale: 0 },
        ] {
            let amounts = sums.amounts(&memory, ty, 0).unwrap().unwrap();
            assert_eq!(amounts.len(), len * ty.words());
            for (i, x) in amounts.whole().chunks_exact(ty.words()).enumerate() {
                assert_eq!(x[0], i as u64, "{ty:?}");
                assert!(x[1..].iter().all(|&w| w == 0), "{ty:?}, cell {i}");
            }
        }
    }

    #[test]
    fn a_count_is_a_u64_and_nothing_else() {
        let of = |sum: &[u64]| amount(sum, AmountType::Uint64, 0);
        assert_eq!(of(&[u64::MAX, 0]), Some([u64::MAX, 0, 0, 0]));
        assert_eq!(of(&[0, 1]), None, "2^64");
        assert_eq!(of(&[u64::MAX, u64::MAX]), None, "-1");
    }

    #[test]
    fn a_type_has_a_code_and_comes_back_from_it() {
        for (ty, code) in [
            (AmountType::Uint64, [0, 0]),
            (AmountType::Decimal128 { scale: 76 }, [1, 76]),
            (AmountType::Decimal128 { scale: -2 }, [1, u64::MAX - 1]),
            (AmountType::Decimal256 { scale: -76 }, [2, u64::MAX - 75]),
            (AmountType::Float64, [3, 0]),
        ] {
            assert_eq!(ty.code(), code, "{ty:?}");
            assert_eq!(AmountType::decode(code), Some(ty));
        }
        for code in [[0, 1], [3, 1], [4, 0], [1, 128], [2, 1 << 32]] {
            assert_eq!(AmountType::decode(code), None, "{code:?}");
        }
    }

    #[test]
    fn a_decimal_holds_76_digits_of_either_sign_and_no_more() {
        let ty = AmountType::Decimal256 { scale: 2 };
        let bound = power_of_ten(76);
        let mut most = bound;
        plus(&mut most, &[1], true);
        for negative in [false, true] {
            // In cells of five words, as an amount of four.
            let of = |x: [u64; 4]| {
                let mut cell = [x[0], x[1], x[2], x[3], 0];
                if negative {
                    negate(&mut cell);
                }
                amount(&cell, ty, 0)
            };
            let mut same = most;
            if negative {
                negate(&mut same);
            }
            assert_eq!(of(most), Some(same));
            assert_eq!(of(bound), None);
        }
        assert_eq!(bound[0], 0, "10^76 is a multiple of 2^64");
        assert_eq!(
            power_of_ten(38)[..2],
            [0x098a_2240_0000_0000, 0x4b3b_4ca8_5a86_c47a]
        );
    }
}
