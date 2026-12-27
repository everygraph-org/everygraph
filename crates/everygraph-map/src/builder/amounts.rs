// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What each pair of the graph counts in the measures of a map (§ 5.3), and their exact
//! sums.
//!
//! The amount of a pair is 1 to 4 words of 64 bits, as its measure's array holds it. A sum is
//! an integer in two's complement, of as many words as every sum of the graph's amounts
//! fits: in units of 1, or for floats of the lowest bit of any of them. So sums do not depend
//! on an order, and a float is rounded once.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::measure::Counted;
use everygraph_core::{ByteSource, ExactSum, index, le, par, widen};
use everygraph_format::adjacency::{AdjacencyEvents, AdjacencyIndex};
use everygraph_format::columns::{ColumnLayout, ColumnType, SectionNames};
use everygraph_format::container::Container;

use super::{BuildError, invalid};
use crate::egmap::{Amount, Element, MeasureKind, Values, Wide};

/// The per-pair columns of the out-adjacency, and that of the multiplicities when the build
/// added up the repeated pairs.
const PAIR: &str = "adjacency.out.pair";
const EDGES: &str = "edges";
/// The scopes of the edge columns, the one whose digest names a column first (§ 5.3).
const SOURCES: [&str; 3] = ["adjacency.out.event", PAIR, "edges"];
/// The most words that a pair takes in all the measures of a map.
const PAIR_WORDS: usize = 32;
/// Rows of a column that a task reads.
const ROWS: NonZeroUsize = NonZeroUsize::new(1 << 16).expect("not zero");
/// `2^-1074`, the unit of every float.
const LOWEST: i32 = -1074;

/// A measure of the map.
#[derive(Clone, Debug)]
pub(super) struct Kind {
    pub(super) counted: Counted,
    /// What the metadata says that it counts.
    pub(super) of: MeasureKind,
    /// Where a pair has its amount, and where the sums of one direction have its sum: none
    /// for the amount of `pairs`, always 1.
    pub(super) pair: Range<usize>,
    pub(super) sum: Range<usize>,
    from: From,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum From {
    One,
    Events,
    /// The column of this place; the exponent of the unit of its floats.
    Column(usize, u32),
}

/// The measures of a map, the main one first.
#[derive(Debug)]
pub(super) struct Amounts<'f> {
    pub(super) kinds: Vec<Kind>,
    events: Option<AdjacencyEvents<'f>>,
    columns: Vec<Column<'f>>,
}

impl<'f> Amounts<'f> {
    /// Those of `counted` over the pairs of the lists `lists` of `file`.
    pub(super) fn open<S: ByteSource>(
        file: &'f Container<S>,
        lists: &AdjacencyIndex,
        counted: &[Counted],
    ) -> Result<Self, BuildError> {
        let mut all = Self {
            kinds: Vec::new(),
            events: None,
            columns: Vec::new(),
        };
        let (mut pair, mut sum) = (0, 0);
        for c in counted {
            let (from, of, bits) = all.source(file, lists, c)?;
            let words = if of == MeasureKind::Pairs {
                0
            } else {
                words(&of)
            };
            // The bits of the largest amount, of the number of amounts, and a sign.
            let count = u64::BITS - lists.entries().leading_zeros();
            let width = (bits + count + 1).div_ceil(u64::BITS) as usize;
            all.kinds.push(Kind {
                counted: c.clone(),
                of,
                pair: pair..pair + words,
                sum: sum..sum + width,
                from,
            });
            (pair, sum) = (pair + words, sum + width);
        }
        if pair > PAIR_WORDS {
            return Err(invalid("too many measures for one map"));
        }
        Ok(all)
    }

    /// Where the amounts of `counted` come from, what they are, and the bits of the largest.
    fn source<S: ByteSource>(
        &mut self,
        file: &'f Container<S>,
        lists: &AdjacencyIndex,
        counted: &Counted,
    ) -> Result<(From, MeasureKind, u32), BuildError> {
        let record = file
            .provenance("adjacency.out.index")
            .map_err(HierarchyError::from)?;
        let record = record.unwrap_or_default();
        let duplicates = record.parameters.get("duplicates").map(String::as_str);
        let mut column = |name: &str| -> Result<_, BuildError> {
            let column = Column::open(file, name)?;
            if column.layout.rows() != lists.entries() {
                return Err(invalid("a column of another length than the pairs"));
            }
            let (ty, at) = (column.layout.ty(), self.columns.len());
            let (lowest, bits) = match column.form {
                Form::Float => column.exponents()?,
                _ => (0, 8 * u32::try_from(ty.width()).unwrap_or(0)),
            };
            self.columns.push(column);
            Ok((From::Column(at, lowest), ty, bits))
        };
        match counted {
            Counted::Pairs => Ok((From::One, MeasureKind::Pairs, 1)),
            Counted::Events if duplicates == Some("sum") => {
                let (from, _, bits) = column(EDGES)?;
                Ok((from, MeasureKind::Events, bits))
            }
            Counted::Events => {
                let Some(bytes) = in_memory(file, "adjacency.out.events")? else {
                    return Ok((From::One, MeasureKind::Events, 1));
                };
                self.events =
                    Some(AdjacencyEvents::parse(bytes, lists).map_err(HierarchyError::from)?);
                Ok((From::Events, MeasureKind::Events, u64::BITS))
            }
            Counted::Sum(name) => {
                let (from, ty, bits) = column(name)?;
                // Where repeated pairs are dropped, the column holds the value of the row that
                // is kept, and not a sum.
                let amount = amount(ty, duplicates != Some("collapse"))
                    .ok_or_else(|| invalid(format!("the column {name} holds no numbers")))?;
                let mut sections = SOURCES
                    .map(|scope| SectionNames::new(scope, name).column)
                    .into_iter();
                let digest = match sections.find(|section| file.get(section).is_some()) {
                    Some(section) => file.column_digest(&section).map_err(HierarchyError::from)?,
                    None => None,
                };
                let of = MeasureKind::Sum {
                    column: name.clone(),
                    digest: digest.map(|d| *d.as_bytes()),
                    amount,
                };
                Ok((from, of, bits))
            }
        }
    }

    /// The words of a pair in all measures, and those of its sums in one direction.
    pub(super) fn pair_words(&self) -> usize {
        self.kinds.last().map_or(0, |k| k.pair.end)
    }

    pub(super) fn sum_words(&self) -> usize {
        self.kinds.last().map_or(0, |k| k.sum.end)
    }

    /// Calls `body` with the place in its list and the amounts of each of the `len` entries
    /// from `first` on.
    pub(super) fn each(
        &self,
        first: u64,
        len: usize,
        mut body: impl FnMut(usize, &[u64]) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        let words = self.pair_words();
        let mut events = match &self.events {
            Some(e) => Some(e.multiplicities_from(first).map_err(HierarchyError::from)?),
            None => None,
        };
        let mut pair = [0; PAIR_WORDS];
        for i in 0..len {
            for k in &self.kinds {
                let out = &mut pair[k.pair.clone()];
                match k.from {
                    From::One => out.fill(1),
                    From::Events => {
                        out[0] = events.as_mut().and_then(Iterator::next).unwrap_or(0);
                    }
                    From::Column(at, _) => self.columns[at].read(first + widen(i), out),
                }
            }
            body(i, &pair[..words])?;
        }
        Ok(())
    }

    /// Adds the amounts `pair` of a pair to the sums `to`.
    pub(super) fn add(&self, to: &mut [u64], pair: &[u64]) {
        for k in &self.kinds {
            let (to, x) = (&mut to[k.sum.clone()], &pair[k.pair.clone()]);
            match k.from {
                From::One => plus(to, &[1], 0),
                From::Column(at, lowest) if self.columns[at].form == Form::Float => {
                    let (mantissa, exponent, negative) = split(f64::from_bits(x[0]));
                    if mantissa == 0 {
                        continue;
                    }
                    let shift = exponent - lowest;
                    let at = (shift / u64::BITS) as usize;
                    let wide = u128::from(mantissa) << (shift % u64::BITS);
                    let wide = if negative { wide.wrapping_neg() } else { wide };
                    let fill = if negative { u64::MAX } else { 0 };
                    plus(&mut to[at..], &halves(wide), fill);
                }
                _ => {
                    let signed = !matches!(k.of, MeasureKind::Events);
                    let negative = signed && x.last().is_some_and(|w| w >> 63 == 1);
                    plus(to, x, if negative { u64::MAX } else { 0 });
                }
            }
        }
    }

    /// Adds the sums `x` to the sums `to`, of one direction or more.
    pub(super) fn join(&self, to: &mut [u64], x: &[u64]) {
        let width = self.sum_words();
        for (to, x) in to.chunks_exact_mut(width).zip(x.chunks_exact(width)) {
            for k in &self.kinds {
                plus(&mut to[k.sum.clone()], &x[k.sum.clone()], 0);
            }
        }
    }

    /// The sum that `sums`, those of one direction, have for `kind`; `None` when it is past
    /// the type of its amounts.
    pub(super) fn settle(&self, kind: &Kind, sums: &[u64]) -> Option<Wide> {
        let sum = &sums[kind.sum.clone()];
        let sum = match kind.from {
            From::Column(at, lowest) if self.columns[at].form == Form::Float => {
                Wide::of_float(rounded(sum, lowest)?)
            }
            _ => Wide::of_words(sum),
        };
        kind.fits(sum)
    }
}

impl Kind {
    /// The words of an amount.
    pub(super) fn words(&self) -> usize {
        words(&self.of)
    }

    pub(super) fn float(&self) -> bool {
        self.of.element() == Some(Element::F64)
    }

    /// `amount`, if it is one of this measure.
    fn fits(&self, amount: Wide) -> Option<Wide> {
        let zero = Wide::default();
        let fits = match self.of {
            MeasureKind::Sum { amount: ty, .. } => match ty {
                Amount::Decimal128(_) => amount.within(Wide::ten_to(38)),
                Amount::Decimal256(_) => amount.within(Wide::ten_to(76)),
                Amount::Float64 => amount.float().is_finite(),
            },
            _ => !zero.above(amount) && amount.words()[1..].iter().all(|&w| w == 0),
        };
        fits.then_some(amount)
    }

    /// The amount whose words, as an array holds them, are `words`; those of `pairs` have none.
    pub(super) fn amount(&self, words: &[u64]) -> Wide {
        match self.of {
            _ if words.is_empty() => Wide::of_words(&[1, 0]),
            _ if self.float() => Wide::of_float(f64::from_bits(words[0])),
            MeasureKind::Sum { .. } => Wide::of_words(words),
            _ => Wide::of_words(&[words[0], 0]),
        }
    }

    /// The amounts of the two directions added, for a float rounded once more; `None` when it
    /// is past the type.
    pub(super) fn both(&self, one: Wide, other: Wide) -> Option<Wide> {
        self.fits(if self.float() {
            Wide::of_float(one.float() + other.float())
        } else {
            one.plus(other)
        })
    }

    /// The words of `amount` in an array.
    pub(super) fn put(&self, amount: Wide, out: &mut [u64]) {
        let words = self.words();
        if self.float() {
            out[0] = amount.float().to_bits();
        } else {
            out[..words].copy_from_slice(&amount.words()[..words]);
        }
    }

    /// Gives the amounts of `words`, one after another, to `write` as the array's values.
    pub(super) fn values(
        &self,
        words: &[u64],
        write: impl FnOnce(Values<'_>) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        match self.of.element() {
            // A zero has no sign (§ 1).
            Some(Element::F64) => {
                let v: Vec<f64> = words.iter().map(|&w| f64::from_bits(w) + 0.0).collect();
                write(Values::F64(&v))
            }
            Some(Element::I128) => {
                let of = |w: &[u64; 2]| i128::from(w[1].cast_signed()) << 64 | i128::from(w[0]);
                let v: Vec<i128> = words.as_chunks().0.iter().map(of).collect();
                write(Values::I128(&v))
            }
            Some(Element::I256) => {
                let of = |w: &[u64; 4]| Wide::of_words(w).bytes().unwrap_or_default();
                let v: Vec<[u8; 32]> = words.as_chunks().0.iter().map(of).collect();
                write(Values::I256(&v))
            }
            _ => write(Values::U64(words)),
        }
    }
}

/// The words of an amount of `kind`.
fn words(kind: &MeasureKind) -> usize {
    kind.element().map_or(1, |e| e.width() / 8)
}

/// The type of a sum of values of type `ty`, which are sums already or not
/// (`docs/spec/egmap.md` § 5.3); `None` for a type that has no sum.
fn amount(ty: ColumnType, summed: bool) -> Option<Amount> {
    Some(match ty {
        ColumnType::Decimal128 { precision, scale } if summed || precision <= 26 => {
            Amount::Decimal128(scale)
        }
        ColumnType::Decimal128 { scale, .. } | ColumnType::Decimal256 { scale, .. } => {
            Amount::Decimal256(scale)
        }
        ColumnType::Float32 | ColumnType::Float64 => Amount::Float64,
        _ => {
            Form::of(ty)?;
            Amount::Decimal128(0)
        }
    })
}

/// How the bytes of a value are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Unsigned,
    Signed,
    Float,
}

impl Form {
    /// That of a type of numbers.
    fn of(ty: ColumnType) -> Option<Self> {
        match ty {
            ColumnType::UInt8 | ColumnType::UInt16 | ColumnType::UInt32 | ColumnType::UInt64 => {
                Some(Self::Unsigned)
            }
            ColumnType::Int8
            | ColumnType::Int16
            | ColumnType::Int32
            | ColumnType::Int64
            | ColumnType::Decimal128 { .. }
            | ColumnType::Decimal256 { .. } => Some(Self::Signed),
            ColumnType::Float32 | ColumnType::Float64 => Some(Self::Float),
            _ => None,
        }
    }
}

/// A column with one value a pair, of a file in memory; a null row is 0, as it is stored.
#[derive(Debug)]
struct Column<'f> {
    layout: ColumnLayout,
    bytes: &'f [u8],
    form: Form,
}

impl<'f> Column<'f> {
    fn open<S: ByteSource>(file: &'f Container<S>, name: &str) -> Result<Self, BuildError> {
        let names = SectionNames::new(PAIR, name);
        let bytes = |section: &str| {
            in_memory(file, section)?
                .ok_or_else(|| invalid(format!("the pairs of the graph have no column {name}")))
        };
        let layout = ColumnLayout::parse(bytes(&names.layout)?)
            .map_err(|e| invalid(format!("the column {name}: {e}")))?;
        let bytes = bytes(&names.column)?;
        let form = Form::of(layout.ty())
            .ok_or_else(|| invalid(format!("the column {name} holds no numbers")))?;
        if layout.column_len() != widen(bytes.len()) {
            return Err(invalid(format!(
                "the column {name} is of another length than its layout says"
            )));
        }
        Ok(Self {
            layout,
            bytes,
            form,
        })
    }

    /// Puts the value of row `row` into the words `out` of an amount.
    fn read(&self, row: u64, out: &mut [u64]) {
        let per = self.layout.batch_rows();
        let batch = &self.layout.batches()[index(row / per)];
        let width = index(self.layout.ty().width());
        let at = index(batch.values.start) + index(row % per) * width;
        let raw = &self.bytes[at..][..width];
        if self.form == Form::Float {
            let value = match raw.len() {
                4 => f32::from_le_bytes(le::array(raw, 0)).into(),
                _ => f64::from_le_bytes(le::array(raw, 0)),
            };
            out[0] = value.to_bits();
            return;
        }
        let negative = self.form == Form::Signed && raw.last().is_some_and(|&b| b >= 0x80);
        let mut all = [if negative { 0xFF } else { 0 }; 32];
        all[..width].copy_from_slice(raw);
        for (word, bytes) in out.iter_mut().zip(all.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
    }

    /// The least exponent (as [`split`]) of a value of a column of floats that is not 0, and
    /// the bits of the largest value from there.
    fn exponents(&self) -> Result<(u32, u32), BuildError> {
        let parts = par::map_ranges(index(self.layout.rows()), ROWS, |rows| {
            let (mut least, mut most, mut finite) = (u32::MAX, 0, true);
            for row in rows {
                let mut bits = [0];
                self.read(widen(row), &mut bits);
                let value = f64::from_bits(bits[0]);
                finite &= value.is_finite();
                if value != 0.0 {
                    let (_, exponent, _) = split(value);
                    (least, most) = (least.min(exponent), most.max(exponent));
                }
            }
            (least, most, finite)
        });
        let all =
            |a: (u32, u32, bool), b: (u32, u32, bool)| (a.0.min(b.0), a.1.max(b.1), a.2 && b.2);
        let (least, most, finite) = parts.into_iter().fold((u32::MAX, 0, true), all);
        if !finite {
            let name = self.layout.name();
            return Err(invalid(format!(
                "the column {name} holds a value that is not finite: it has no sum"
            )));
        }
        let least = least.min(most);
        Ok((least, 53 + most - least))
    }
}

/// The section `name` of a file in memory; `None` when the file has none.
pub(super) fn in_memory<'f, S: ByteSource>(
    file: &'f Container<S>,
    name: &str,
) -> Result<Option<&'f [u8]>, BuildError> {
    let Some(entry) = file.get(name) else {
        return Ok(None);
    };
    let bytes = file.source().slice(entry.offset..entry.offset + entry.len);
    let missing = || {
        invalid(format!(
            "the section {name} of the graph file is not in memory"
        ))
    };
    bytes.map(Some).ok_or_else(missing)
}

/// The integer `m` below 2^53 and the exponent `e` with `|x| = m · 2^(e − 1074)`, for a finite
/// `x`, and whether it is below 0.
fn split(x: f64) -> (u64, u32, bool) {
    let bits = x.to_bits();
    let exponent = u32::try_from(bits >> 52 & 0x7FF).unwrap_or(0);
    let fraction = bits & ((1 << 52) - 1);
    match exponent {
        0 => (fraction, 0, x < 0.0),
        e => (fraction | 1 << 52, e - 1, x < 0.0),
    }
}

fn halves(x: u128) -> [u64; 2] {
    let (low, high) = (x.to_le_bytes(), (x >> 64).to_le_bytes());
    [le::array(&low, 0), le::array(&high, 0)].map(u64::from_le_bytes)
}

/// Adds `x`, whose words after the last are `fill`, to `to`, in two's complement.
fn plus(to: &mut [u64], x: &[u64], fill: u64) {
    let mut carry = false;
    for (i, to) in to.iter_mut().enumerate() {
        let x = x.get(i).copied().unwrap_or(fill);
        let (sum, over) = to.overflowing_add(x);
        let (sum, again) = sum.overflowing_add(u64::from(carry));
        (*to, carry) = (sum, over || again);
    }
}

/// The float nearest to `sum` units of `2^(lowest − 1074)`; `None` when it is not finite.
#[allow(clippy::cast_precision_loss)]
fn rounded(sum: &[u64], lowest: u32) -> Option<f64> {
    let negative = sum.last().is_some_and(|w| w >> 63 == 1);
    let mut size = [0; 40];
    let size = &mut size[..sum.len()];
    if negative {
        // Its complement and 1.
        let not = sum.iter().map(|w| !w);
        size.iter_mut().zip(not).for_each(|(s, w)| *s = w);
        plus(size, &[1], 0);
    } else {
        size.copy_from_slice(sum);
    }
    let mut all = ExactSum::new();
    let first = LOWEST + i32::try_from(lowest).ok()?;
    for (word, at) in size.iter().zip((first..).step_by(64)) {
        for (half, at) in [(word & 0xFFFF_FFFF, at), (word >> 32, at + 32)] {
            if half != 0 {
                // Exact: 32 bits, the lowest of which is not below 2^-1074.
                all.add(half as f64 * power(at / 2) * power(at - at / 2));
            }
        }
    }
    let value = all.value();
    let value = if negative { -value } else { value };
    value.is_finite().then_some(value)
}

/// `2^e`, for a power whose float is normal.
fn power(e: i32) -> f64 {
    f64::from_bits(u64::try_from(e + 1023).unwrap_or(0) << 52)
}
