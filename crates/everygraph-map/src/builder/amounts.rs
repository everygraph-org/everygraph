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
use everygraph_core::{
    ByteSource, ExactSum, Held, Memory, MemoryError, MemoryKind, index, le, par, widen,
};
use everygraph_format::adjacency::{AdjacencyEvents, AdjacencyIndex};
use everygraph_format::columns::{ColumnLayout, ColumnType, SectionNames};
use everygraph_format::container::{Container, ContainerError};

use super::{BuildError, invalid};
use crate::egmap::{Amount, Element, MeasureKind, Values, Wide};

/// The per-pair columns of the out-adjacency, and that of the multiplicities when the build
/// added up the repeated pairs.
const PAIR: &str = "adjacency.out.pair";
/// How many events each pair has, where the build kept them all.
const EVENTS: &str = "adjacency.out.events";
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

/// What a measure counts, and what a pass over its column finds: a plan has it, so that a
/// build does not read the column for it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Known {
    pub(super) counted: Counted,
    /// The exponent of the unit of its floats, 0 for integers and decimals.
    unit: u32,
    /// The bits of the largest amount.
    bits: u32,
}

impl Known {
    pub(super) fn of<S: ByteSource>(
        file: &Container<S>,
        lists: &AdjacencyIndex,
        counted: &Counted,
    ) -> Result<Self, BuildError> {
        let (unit, bits) = match column_of(counted, &duplicates(file)?) {
            Some(name) => {
                let column = Column::open(file, lists, name)?;
                match column.form {
                    Form::Float => column.exponents()?,
                    _ => (
                        0,
                        8 * u32::try_from(column.layout.ty().width()).unwrap_or(0),
                    ),
                }
            }
            None if *counted == Counted::Events && file.get(EVENTS).is_some() => (0, u64::BITS),
            None => (0, 1),
        };
        Ok(Self {
            counted: counted.clone(),
            unit,
            bits,
        })
    }
}

/// What the graph file says that its build did with the repeated pairs.
fn duplicates<S: ByteSource>(file: &Container<S>) -> Result<String, BuildError> {
    let record = file.provenance("adjacency.out.index")?.unwrap_or_default();
    Ok((record.parameters.get("duplicates").cloned()).unwrap_or_default())
}

/// The per-pair column that `counted` adds up, if it adds one up.
fn column_of<'c>(counted: &'c Counted, duplicates: &str) -> Option<&'c str> {
    match counted {
        Counted::Sum(name) => Some(name),
        Counted::Events if duplicates == "sum" => Some(EDGES),
        _ => None,
    }
}

/// Whether some pairs of `file` have more than one event, or may have.
pub(super) fn repeats<S: ByteSource>(file: &Container<S>) -> Result<bool, BuildError> {
    Ok(duplicates(file)? == "sum" || file.get(EVENTS).is_some())
}

/// The measures of a map, the main one first.
#[derive(Debug)]
pub(super) struct Amounts<'f> {
    pub(super) kinds: Vec<Kind>,
    columns: Vec<Column<'f>>,
}

/// How many events each pair has, where a measure counts them.
#[derive(Debug)]
pub(super) struct Events<'f>(Option<Held<AdjacencyEvents<'f>>>);

impl<'f> Amounts<'f> {
    /// Those of `known` over the pairs of the lists `lists` of `file`.
    pub(super) fn open<S: ByteSource>(
        file: &'f Container<S>,
        lists: &AdjacencyIndex,
        known: &[Known],
    ) -> Result<Self, BuildError> {
        let mut all = Self {
            kinds: Vec::new(),
            columns: Vec::new(),
        };
        let (mut pair, mut sum) = (0, 0);
        for k in known {
            let (from, of) = all.source(file, lists, k)?;
            let words = if of == MeasureKind::Pairs {
                0
            } else {
                words(&of)
            };
            // The bits of the largest amount, of the number of amounts, and a sign.
            let count = u64::BITS - lists.entries().leading_zeros();
            let width = (k.bits + count + 1).div_ceil(u64::BITS) as usize;
            all.kinds.push(Kind {
                counted: k.counted.clone(),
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

    /// Where the amounts of `known` come from, and what they are.
    fn source<S: ByteSource>(
        &mut self,
        file: &'f Container<S>,
        lists: &AdjacencyIndex,
        known: &Known,
    ) -> Result<(From, MeasureKind), BuildError> {
        let duplicates = duplicates(file)?;
        let Some(name) = column_of(&known.counted, &duplicates) else {
            if known.counted == Counted::Pairs {
                return Ok((From::One, MeasureKind::Pairs));
            }
            let from = file.get(EVENTS).map_or(From::One, |_| From::Events);
            return Ok((from, MeasureKind::Events));
        };
        let column = Column::open(file, lists, name)?;
        let (from, ty) = (
            From::Column(self.columns.len(), known.unit),
            column.layout.ty(),
        );
        self.columns.push(column);
        if known.counted == Counted::Events {
            return Ok((from, MeasureKind::Events));
        }
        // Where repeated pairs are dropped, the column holds the value of the row that is
        // kept, and not a sum.
        let amount = amount(ty, duplicates != "collapse")
            .ok_or_else(|| invalid(format!("the column {name} holds no numbers")))?;
        let mut sections = SOURCES
            .map(|scope| SectionNames::new(scope, name).column)
            .into_iter();
        let digest = match sections.find(|section| file.get(section).is_some()) {
            Some(section) => file.column_digest(&section).map_err(HierarchyError::from)?,
            None => None,
        };
        let of = MeasureKind::Sum {
            column: name.to_owned(),
            digest: digest.map(|d| *d.as_bytes()),
            amount,
        };
        Ok((from, of))
    }

    /// The events of the pairs, if a measure counts them.
    pub(super) fn events<S: ByteSource>(
        &self,
        file: &'f Container<S>,
        lists: &AdjacencyIndex,
        memory: &Memory,
    ) -> Result<Events<'f>, BuildError> {
        if !self.kinds.iter().any(|k| k.from == From::Events) {
            return Ok(Events(None));
        }
        let bytes = in_memory(file, EVENTS)?;
        let bytes = bytes.ok_or_else(|| invalid("no events of the pairs"))?;
        let room = memory.reserve("map events", MemoryKind::Anonymous, self.events_bytes(file));
        let room = room.map_err(MemoryError::from)?;
        let events = AdjacencyEvents::parse(bytes, lists).map_err(HierarchyError::from)?;
        Ok(Events(Some(Held::new(events, room))))
    }

    /// The most bytes that the events of the pairs of `file` take: their section again, and as
    /// much for finding one.
    pub(super) fn events_bytes<S: ByteSource>(&self, file: &Container<S>) -> u64 {
        let counted = self.kinds.iter().any(|k| k.from == From::Events);
        file.get(EVENTS)
            .filter(|_| counted)
            .map_or(0, |e| 2 * e.len)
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
        events: &Events<'_>,
        first: u64,
        len: usize,
        mut body: impl FnMut(usize, &[u64]) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        let words = self.pair_words();
        let mut events = match &events.0 {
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
                        let next = events.as_mut().and_then(Iterator::next);
                        out[0] = next.ok_or_else(|| invalid("a pair without its events"))?;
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

    /// The amount whose words, as an array holds them, are `words`.
    pub(super) fn amount(&self, words: &[u64]) -> Wide {
        match self.of {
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
    fn open<S: ByteSource>(
        file: &'f Container<S>,
        lists: &AdjacencyIndex,
        name: &str,
    ) -> Result<Self, BuildError> {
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
        if layout.rows() != lists.entries() {
            return Err(invalid("a column of another length than the pairs"));
        }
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

/// The section `name` of a file in memory, checked; `None` when the file has none.
pub(super) fn in_memory<'f, S: ByteSource>(
    file: &'f Container<S>,
    name: &str,
) -> Result<Option<&'f [u8]>, BuildError> {
    let Some(section) = file.find(name).map_err(ContainerError::from)? else {
        return Ok(None);
    };
    let bytes = section.in_memory().map_err(ContainerError::from)?;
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

#[cfg(test)]
mod tests {
    use everygraph_core::MemorySource;
    use everygraph_format::adjacency::{ListWriter, encode_events, events_section_bytes};
    use everygraph_format::columns::{self, ColumnSpec, write_column};
    use everygraph_format::container::{self, Writer};

    use super::*;

    fn negative(v: Wide) -> Wide {
        let not = v.words().map(|w| !w);
        Wide::of_words(&not).plus(Wide::of_words(&[1, 0]))
    }

    type Sum = Result<(Kind, Option<Wide>), BuildError>;

    /// A graph file of one list of pairs.
    struct Pairs {
        lists: AdjacencyIndex,
        bytes: Vec<u8>,
    }

    impl Pairs {
        /// `len` of them with a column `c` of `values`, two in a batch, or with as many `events`.
        fn new(
            len: usize,
            column: Option<(ColumnType, columns::Values<'_>)>,
            events: &[u64],
        ) -> Self {
            let mut index = ListWriter::new(&Memory::unlimited(), 0).unwrap();
            let mut data = Vec::new();
            index
                .push((0..len).map(|v| u32::try_from(v).unwrap()), &mut data)
                .unwrap();
            let index = index.finish(!events.is_empty(), &mut data).unwrap();
            let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
            let of = container::Kind::ADJACENCY_INDEX;
            w.add_section("adjacency.out.index", of, index.as_bytes(), None)
                .unwrap();
            if !events.is_empty() {
                let bytes = encode_events(widen(len), events.iter().sum(), events.iter().copied());
                let of = container::Kind::ADJACENCY_EVENTS;
                w.add_section(EVENTS, of, &bytes.unwrap(), None).unwrap();
            }
            if let Some((ty, values)) = column {
                let mut spec = ColumnSpec::new("c", ty, widen(len));
                spec.batch_rows = 2;
                write_column(&mut w, PAIR, &spec, values, None).unwrap();
            }
            w.commit().unwrap();
            let bytes = w.into_sink().into_inner();
            Self {
                lists: index,
                bytes,
            }
        }

        fn amounts<R>(
            &self,
            of: &[Counted],
            f: impl FnOnce(&Amounts<'_>, &Events<'_>, u64) -> R,
        ) -> Result<R, BuildError> {
            let source = MemorySource::new(&self.bytes[..]);
            let file = Container::open(&source).unwrap();
            let known: Result<Vec<_>, _> = of
                .iter()
                .map(|c| Known::of(&file, &self.lists, c))
                .collect();
            let amounts = Amounts::open(&file, &self.lists, &known?)?;
            let events = amounts.events(&file, &self.lists, &Memory::unlimited())?;
            Ok(f(&amounts, &events, amounts.events_bytes(&file)))
        }

        /// The sum of `of` over all pairs, from the second on and then the first.
        fn sum(&self, of: Counted) -> Sum {
            self.amounts(&[of], |all, events, _| {
                let mut sums = [0; 40];
                let sums = &mut sums[..all.sum_words()];
                let len = index(self.lists.entries());
                for (first, len) in [(1, len - 1), (0, 1)] {
                    let part = &mut [0; 40][..sums.len()];
                    all.each(events, first, len, |_, pair| {
                        all.add(part, pair);
                        Ok(())
                    })
                    .unwrap();
                    all.join(sums, part);
                }
                (all.kinds[0].clone(), all.settle(&all.kinds[0], sums))
            })
        }
    }

    fn of_c(ty: ColumnType, values: columns::Values<'_>, len: usize) -> Sum {
        Pairs::new(len, Some((ty, values)), &[]).sum(Counted::Sum("c".into()))
    }

    /// A column of each type of integers is read with its sign, and its sum is exact past 64 bits.
    #[test]
    fn a_sum_of_integers_of_any_type_is_exact() {
        macro_rules! check {
            ($($t:ty, $ty:expr;)*) => {$(
                let (least, most) = (<$t>::MIN, <$t>::MAX);
                for values in [[least, most, 1, 0, most, most, 100], [least; 7], [most; 7]] {
                    let exact: i128 = values.iter().map(|&v| i128::from(v)).sum();
                    let (_, sum) = of_c($ty, (&values[..]).into(), values.len()).unwrap();
                    assert_eq!(sum, Some(Wide::signed(&exact.to_le_bytes())), "{:?}", $ty);
                }
            )*};
        }
        check! {
            i8, ColumnType::Int8;
            i16, ColumnType::Int16;
            i32, ColumnType::Int32;
            i64, ColumnType::Int64;
            u8, ColumnType::UInt8;
            u16, ColumnType::UInt16;
            u32, ColumnType::UInt32;
            u64, ColumnType::UInt64;
        }
        let (precision, scale) = (26, 3);
        let most = 10_i128.pow(26) - 1;
        let narrow = [most, -5, most, most];
        let ty = ColumnType::Decimal128 { precision, scale };
        let exact = Wide::signed(&(3 * most - 5).to_le_bytes());
        assert_eq!(of_c(ty, (&narrow).into(), 4).unwrap().1, Some(exact));
        let most = Wide::ten_to(75);
        let values = [
            most,
            most,
            negative(most),
            negative(most),
            Wide::of_words(&[u64::MAX, 6]),
        ];
        let bytes: Vec<_> = values.iter().flat_map(|v| v.bytes().unwrap()).collect();
        let ty = ColumnType::Decimal256 {
            precision: 76,
            scale,
        };
        let sum = of_c(ty, columns::Values::Bytes(&bytes), 5).unwrap().1;
        assert_eq!(sum, Some(values[4]));
    }

    /// The sum of floats is the exact one, rounded once: with parts that cancel, below the least
    /// normal float, and at the most that the words of the sum hold.
    #[test]
    fn a_sum_of_floats_is_the_exact_one_rounded_once() {
        const TINY: f64 = f64::from_bits(1);
        let most = -(power(53) - 1.0) * 256.0;
        for (values, exact) in [
            (vec![1e300, 1.0, -1e300, TINY], 1.0),
            (vec![1e300, TINY, -1e300, 0.0], TINY),
            (
                vec![-TINY, f64::MIN_POSITIVE, -0.0],
                f64::MIN_POSITIVE - TINY,
            ),
            (vec![-3.5, 1.25, 0.0, -1.0], -3.25),
            // Their sum has 64 bits in the unit of the last, and a sign.
            (
                vec![most, most, most, most, most, most, power(52)],
                6.0 * most + power(52),
            ),
            (vec![0.0, -0.0], 0.0),
        ] {
            let (_, sum) = of_c(ColumnType::Float64, (&values[..]).into(), values.len()).unwrap();
            assert_eq!(
                sum.unwrap().float().to_bits(),
                exact.to_bits(),
                "{values:?}"
            );
        }
        let (_, sum) = of_c(ColumnType::Float32, (&[0.5_f32, -2.75, f32::MAX]).into(), 3).unwrap();
        assert_eq!(sum.unwrap().float(), f64::from(f32::MAX) - 2.25);
        let past = of_c(ColumnType::Float64, (&[f64::MAX, f64::MAX]).into(), 2);
        assert_eq!(past.unwrap().1, None);
        for wrong in [f64::NAN, f64::INFINITY] {
            let refused = of_c(ColumnType::Float64, (&[wrong, 1.0]).into(), 2).unwrap_err();
            assert!(refused.to_string().contains("not finite"), "{refused}");
        }
    }

    /// The events of a pair may be any number of 64 bits. A measure has no word more than its
    /// largest sum needs: that of the pairs one, beside events too.
    #[test]
    fn a_sum_has_the_words_that_it_needs() {
        let many = Pairs::new(3, None, &[1 << 62, 1 << 62, (1 << 62) + 1]);
        let (_, sum) = many.sum(Counted::Events).unwrap();
        assert_eq!(sum, Some(Wide::of_words(&[(3 << 62) + 1, 0])));
        for (of, words) in [(Counted::Pairs, 1), (Counted::Events, 2)] {
            let events = of == Counted::Events;
            many.amounts(&[of], |all, _, held| {
                assert_eq!(all.sum_words(), words);
                // The section again, and as much for finding one.
                let section = events_section_bytes(3, (3 << 62) + 1).unwrap();
                assert_eq!(held, if events { 2 * section } else { 0 });
            })
            .unwrap();
        }
        // Past 64 bits there is no number of events, nor below 0.
        let (events, _) = many.sum(Counted::Events).unwrap();
        let [one, most] = [1, u64::MAX].map(|n| Wide::of_words(&[n, 0]));
        assert_eq!(events.both(most, Wide::default()), Some(most));
        assert_eq!(events.both(most, one), None);
        assert_eq!(events.both(Wide::default(), negative(one)), None);
    }

    /// The amounts of a pair have room for 32 words, and no more.
    #[test]
    fn a_map_has_the_measures_that_a_pair_has_room_for() {
        let bytes = [0; 64];
        let ty = ColumnType::Decimal256 {
            precision: 76,
            scale: 0,
        };
        let pairs = Pairs::new(2, Some((ty, columns::Values::Bytes(&bytes))), &[]);
        let mut of = Vec::from([(); PAIR_WORDS / 4].map(|()| Counted::Sum("c".into())));
        assert_eq!(
            pairs.amounts(&of, |all, _, _| all.pair_words()).unwrap(),
            PAIR_WORDS
        );
        of.push(Counted::Events);
        let refused = pairs.amounts(&of, |_, _, _| ()).unwrap_err();
        assert!(
            refused.to_string().contains("too many measures"),
            "{refused}"
        );
    }

    /// A sum of decimals of 128 bits keeps their type for 26 digits, or where the column holds
    /// sums (§ 5.3).
    #[test]
    fn a_sum_has_a_type_that_holds_it() {
        let decimal = |precision| ColumnType::Decimal128 {
            precision,
            scale: 2,
        };
        for (ty, summed, of) in [
            (decimal(26), false, Some(Amount::Decimal128(2))),
            (decimal(27), false, Some(Amount::Decimal256(2))),
            (decimal(38), true, Some(Amount::Decimal128(2))),
            (ColumnType::UInt64, false, Some(Amount::Decimal128(0))),
            (ColumnType::Float32, false, Some(Amount::Float64)),
            (ColumnType::Bool, false, None),
        ] {
            assert_eq!(amount(ty, summed), of, "{ty:?}, {summed}");
        }
    }

    /// An array of floats holds no zero with a sign (§ 1).
    #[test]
    fn a_zero_has_no_sign() {
        let (kind, _) = of_c(ColumnType::Float64, (&[-0.0, 0.0]).into(), 2).unwrap();
        let words = [-0.0, -1.5_f64].map(f64::to_bits);
        kind.values(&words, |values| {
            let Values::F64(v) = values else {
                panic!("{values:?}");
            };
            assert_eq!(
                v.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                [0, words[1]]
            );
            Ok(())
        })
        .unwrap();
    }
}
