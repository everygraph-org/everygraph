// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Lines to rows: field splitting, typed fields, and the columns of a [`Batch`].

use std::mem::take;
use std::ops::Range;

use everygraph_core::widen;
use memchr::{memchr, memchr_iter, memrchr};

use super::fast::FastRow;
use super::layout::Cell;
use super::missing::{Codes, Missing, Word, is_none};
use super::output::type_of_node;
use super::records::{End, Quote, Records};
use super::tuning::Tuning;
use super::{
    Batch, ButFor, Delimiter, IdType, Layout, LeadingZeros, Numbers, Problem, ProblemKind, Remarks,
    TextOptions, Times, find, time,
};
use crate::ids::Keys;
use crate::table::Say;

/// Bytes of a line kept as the excerpt of a problem.
pub(super) const EXCERPT: usize = 160;

/// Ids of a column of a [`Batch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ids {
    /// Integer ids ([`IdType::Integer`] and [`IdType::Hex`]).
    Integer(Vec<u64>),
    /// Signed integer ids ([`IdType::Signed`]).
    Signed(Vec<i64>),
    /// The bytes of each id ([`IdType::String`]).
    String(Strings),
}

impl Ids {
    /// Number of ids.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Integer(ids) => ids.len(),
            Self::Signed(ids) => ids.len(),
            Self::String(ids) => ids.len(),
        }
    }

    /// Whether there are no ids.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The identifiers, as keys of the dictionary.
    pub(crate) fn keys(&self) -> Keys<'_> {
        match self {
            Self::Integer(ids) => Keys::UInt(ids),
            Self::Signed(ids) => Keys::Int(ids),
            Self::String(ids) => ids.keys(),
        }
    }

    fn truncate(&mut self, len: usize) {
        match self {
            Self::Integer(ids) => ids.truncate(len),
            Self::Signed(ids) => ids.truncate(len),
            Self::String(ids) => ids.truncate(len),
        }
    }
}

/// A column of byte strings, stored end to end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Strings {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Strings {
    fn with_capacity(strings: usize, bytes: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(bytes),
            ends: Vec::with_capacity(strings),
        }
    }

    /// Bytes held, with the room reserved.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn held_bytes(&self) -> usize {
        self.bytes.capacity() + self.ends.capacity() * size_of::<usize>()
    }

    /// Appends `value`.
    pub(super) fn push_bytes(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
        self.ends.push(self.bytes.len());
    }

    /// Whether `bytes` more bytes fit without the buffer growing.
    pub(super) fn has_room(&self, bytes: usize) -> bool {
        self.bytes.capacity() - self.bytes.len() >= bytes
    }

    /// Number of strings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether there are no strings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// String `i`.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&[u8]> {
        let end = *self.ends.get(i)?;
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        Some(&self.bytes[start..end])
    }

    /// The strings in order.
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.len()).filter_map(|i| self.get(i))
    }

    /// The strings, as keys of the dictionary.
    pub(crate) fn keys(&self) -> Keys<'_> {
        Keys::Bytes {
            bytes: &self.bytes,
            first: 0,
            ends: &self.ends,
        }
    }

    /// Appends the text of `field` of `line`.
    #[inline(always)]
    fn push(&mut self, line: &[u8], field: Field) {
        if field.escaped {
            self.bytes.extend(field.unescaped(line));
        } else {
            self.bytes.extend_from_slice(field.value(line));
        }
        self.ends.push(self.bytes.len());
    }

    fn truncate(&mut self, len: usize) {
        if len < self.ends.len() {
            self.ends.truncate(len);
            self.bytes.truncate(self.ends.last().copied().unwrap_or(0));
        }
    }
}

/// Position of a field in its line; for a quoted field, of the text between the quotes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Field {
    start: usize,
    end: usize,
    /// Quoted, with `""` inside.
    escaped: bool,
}

impl Field {
    /// The place after it in `line`, and after the quote that closes a cell.
    pub(super) fn past(self, line: &[u8]) -> usize {
        self.end + usize::from(self.is_cell(line))
    }

    /// Whether it is between quotes in `line`.
    pub(super) fn is_cell(self, line: &[u8]) -> bool {
        self.start > 0 && line[self.start - 1] == b'"'
    }

    /// The bytes of the field; `""` stands for `"` in one that is [`escaped`](Self::escaped).
    pub(super) fn value(self, line: &[u8]) -> &[u8] {
        &line[self.start..self.end]
    }

    /// Whether its text is `text`.
    pub(super) fn is(self, text: &[u8], line: &[u8]) -> bool {
        match self.escaped {
            true => self.unescaped(line).eq(text.iter().copied()),
            false => self.value(line) == text,
        }
    }

    /// Whether it is quoted with `""` inside.
    pub(super) const fn is_escaped(self) -> bool {
        self.escaped
    }

    /// The field without the fraction of an integer that a program wrote as a decimal; as it is
    /// when it has none.
    fn integer(self, line: &[u8]) -> Result<Self, ProblemKind> {
        match decimal_id(self.value(line)) {
            None => Ok(self),
            Some(DecimalId { is_lost: true, .. }) => Err(ProblemKind::LostDigits),
            Some(DecimalId { digits, .. }) => Ok(Self {
                end: self.start + digits,
                ..self
            }),
        }
    }

    /// The text of the field, `""` made `"` when it is quoted.
    pub(super) fn unescaped(self, line: &[u8]) -> impl Iterator<Item = u8> {
        let mut quote = false;
        self.value(line).iter().copied().filter(move |&b| {
            quote = self.escaped && b == b'"' && !quote;
            quote || !self.escaped || b != b'"'
        })
    }
}

/// Whether `line` draws a rule, as a database client writes one under the names of the columns,
/// `---------- ----------` or `|---+---|`: it has two marks that draw a line side by side, and nothing
/// but such marks, the `delimiter`, bars, colons and blanks. A cell in quotes draws none.
pub(super) fn is_rule(line: &[u8], delimiter: Option<u8>) -> bool {
    let draws = |c: char| "-=_~*+".contains(c) || matches!(c, '\u{2500}'..='\u{257f}');
    let is_mark = |c: char| {
        draws(c) || "|: \t".contains(c) || delimiter.is_some_and(|mark| char::from(mark) == c)
    };
    let first = line.iter().find(|&&b| !is_blank(b));
    if first.is_none_or(u8::is_ascii_alphanumeric) {
        return false;
    }
    str::from_utf8(line).is_ok_and(|text| {
        let two = text.chars().zip(text.chars().skip(1));
        text.chars().all(is_mark) && two.into_iter().any(|(one, next)| one == next && draws(one))
    })
}

/// The lines of a record: a quoted cell may hold line breaks.
pub(super) fn lines_of(record: &[u8]) -> u64 {
    1 + widen(memchr_iter(b'\n', record).count())
}

pub(super) const fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// Whether a line of fields that `delimiter` separates holds no row: it has nothing but
/// blanks. A tab is a delimiter, and no blank, where tabs separate the fields.
pub(super) fn is_empty(line: &[u8], delimiter: Option<u8>) -> bool {
    line.iter().all(|&b| is_blank(b) && Some(b) != delimiter)
}

/// Splits `line`, a record without its line end, into its fields (at runs of blanks when
/// `delimiter` is `None`) and gives each to `visit`, in order.
///
/// Blanks around a field are not part of it. A field that starts with `"` is quoted, as
/// [`Records::quote`] says; one that is not makes the line malformed, but with tabs and with
/// blanks, where it is read as it is written. Returns whether there is one of these whose quote
/// nothing closes. Between blanks, a last field in braces has blanks in it, as the attributes
/// that `NetworkX` writes after the two ends of an edge: `{'weight': 3, 'year': 2020}`.
pub(super) fn each_field(
    line: &[u8],
    delimiter: Option<u8>,
    mut visit: impl FnMut(Field),
) -> Result<bool, (ProblemKind, Range<usize>)> {
    let records = Records::of_lines(delimiter);
    let blank = |b: u8| is_blank(b) && Some(b) != delimiter;
    let n = line.len();
    let (mut i, mut open) = (0, false);
    // Only the first field that starts with a brace is looked at, so that no line is read again
    // for each of its fields.
    let mut braces = delimiter.is_none();
    loop {
        let mut start = i;
        while start < n && blank(line[start]) {
            start += 1;
        }
        if start == n && delimiter.is_none() {
            return Ok(open);
        }
        let mut quoted = None;
        if line.get(start) == Some(&b'"') {
            match records.quote(line, start + 1, true, false) {
                Quote::Cell {
                    close,
                    next,
                    escaped,
                } => {
                    let field = Field {
                        start: start + 1,
                        end: close,
                        escaped,
                    };
                    quoted = Some((field, next));
                }
                Quote::TextAfter(end) if records.is_strict() => {
                    return Err((ProblemKind::TextAfterQuote, start..end));
                }
                Quote::TextAfter(_) => {}
                Quote::Unclosed | Quote::More if records.is_strict() => {
                    return Err((ProblemKind::UnclosedQuote, start..n));
                }
                Quote::Unclosed | Quote::More => open = true,
            }
        }
        let (field, next) = quoted.unwrap_or_else(|| {
            let rest = &line[start..];
            let end = match delimiter {
                Some(d) => find(d, rest),
                None if rest.starts_with(b"{") && take(&mut braces) && are_braced(rest) => None,
                None => rest.iter().position(|&b| is_blank(b)),
            };
            let next = end.map_or(n, |k| start + k);
            let mut end = next;
            while end > start && blank(line[end - 1]) {
                end -= 1;
            }
            let field = Field {
                start,
                end,
                escaped: false,
            };
            (field, next)
        });
        visit(field);
        if next == n {
            return Ok(open);
        }
        i = next + usize::from(delimiter.is_some());
    }
}

/// Whether the brace that starts `rest`, the end of a line, is closed by its last byte or never.
fn are_braced(rest: &[u8]) -> bool {
    let Some(inner) = rest.trim_ascii_end().strip_suffix(b"}") else {
        return false;
    };
    let mut within = Within::default();
    inner.iter().all(|&b| {
        within.pass(b);
        within.brackets[Within::BRACES] > 0
    })
}

/// What a place of a line is within: brackets, and a text in quotes. A bracket in quotes is text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Within {
    /// How many of each kind of [`KINDS`](Self::KINDS) are open.
    pub(super) brackets: [usize; 3],
    /// The quote that ends the text.
    pub(super) quote: Option<u8>,
    /// The byte before is a `\` in a text of a program.
    is_escaped: bool,
    before: Option<u8>,
}

impl Within {
    const KINDS: [[u8; 2]; 3] = [*b"()", *b"[]", *b"{}"];
    const BRACES: usize = 2;

    /// Goes past the byte `b`. A quote opens a text where no word goes on (`5"` and `it's` have
    /// none), `'` only in brackets, where a program writes its texts so.
    pub(super) fn pass(&mut self, b: u8) {
        let in_brackets = self.brackets.iter().any(|&open| open > 0);
        let in_word = |b: u8| b.is_ascii_alphanumeric() || !b.is_ascii();
        match self.quote {
            Some(_) if take(&mut self.is_escaped) => {}
            Some(_) if b == b'\\' && in_brackets => self.is_escaped = true,
            Some(quote) => self.quote = Some(quote).filter(|&quote| b != quote),
            None if b == b'"' || b == b'\'' && in_brackets => {
                self.quote = (!self.before.is_some_and(in_word)).then_some(b);
            }
            None => {
                for ([open, close], count) in Self::KINDS.into_iter().zip(&mut self.brackets) {
                    if b == open {
                        *count += 1;
                    } else if b == close {
                        *count = count.saturating_sub(1);
                    }
                }
            }
        }
        self.before = Some(b);
    }

    /// Whether one that is open here was closed at `later`, a place after it.
    pub(super) fn is_left_at(&self, later: &Self) -> bool {
        self.quote.is_some() && later.quote.is_none()
            || (self.brackets.iter().zip(&later.brackets)).any(|(here, later)| later < here)
    }
}

/// A decimal integer below 2^64.
pub(super) fn decimal(b: &[u8]) -> Result<u64, ProblemKind> {
    if b.is_empty() {
        return Err(ProblemKind::Empty);
    }
    let mut value = 0_u64;
    // Nineteen digits are below 10^19 < 2^64: no check needed.
    if b.len() <= 19 {
        for &c in b {
            let d = c.wrapping_sub(b'0');
            if d > 9 {
                return Err(ProblemKind::NotAnInteger);
            }
            value = value * 10 + u64::from(d);
        }
        return Ok(value);
    }
    let mut overflow = false;
    for &c in b {
        let d = c.wrapping_sub(b'0');
        if d > 9 {
            return Err(ProblemKind::NotAnInteger);
        }
        match value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(d)))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
    }
    if overflow {
        Err(ProblemKind::TooLarge)
    } else {
        Ok(value)
    }
}

/// Whether an identifier has digits and nothing else.
pub(super) fn is_digits(b: &[u8]) -> bool {
    b.iter().all(u8::is_ascii_digit)
}

/// An identifier read as a decimal integer below 2^64. One that starts with a zero, but
/// `0`, is another identifier than the integer without the zero: it is refused, unless
/// `zeros` are to be read.
pub(super) fn unsigned(b: &[u8], zeros: bool) -> Result<u64, ProblemKind> {
    match b {
        [b'0', rest @ ..] if !zeros && !rest.is_empty() => Err(if is_digits(rest) {
            ProblemKind::LeadingZero
        } else {
            ProblemKind::NotAnInteger
        }),
        _ => decimal(b),
    }
}

/// Whether `b` is a decimal integer whose digits start with a zero (`00`, `-01`; not `0`
/// or `-0`).
pub(super) fn starts_with_zero(b: &[u8]) -> bool {
    signed(b, false) == Err(ProblemKind::LeadingZero)
}

/// An integer written as a decimal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DecimalId {
    /// The bytes of the integer.
    pub(super) digits: usize,
    /// Whether it is as large as the integers of which a 64-bit float holds not every one.
    pub(super) is_lost: bool,
}

/// Whether `b` is an integer that a program wrote as a decimal: `10.0`, `10,0` in a country with
/// that mark, or `1.2e+18` as pandas has it from 10^16. `1.000` may be a thousand.
pub(super) fn decimal_id(b: &[u8]) -> Option<DecimalId> {
    const EXACT: u64 = 1 << 53;
    let sign = usize::from(b.first() == Some(&b'-'));
    let len = b[sign..].iter().take_while(|c| c.is_ascii_digit()).count();
    let (whole, rest) = b[sign..].split_at(len);
    let fraction = rest.strip_prefix(b".").or_else(|| rest.strip_prefix(b","));
    let (fraction, exponent) = match rest.iter().position(|&c| c == b'e') {
        Some(k) => (
            fraction.map(|_| &rest[1..k]),
            rest[k..].strip_prefix(b"e+")?,
        ),
        None => (Some(fraction?), &b""[..]),
    };
    let is_whole =
        |fraction: &[u8]| fraction.iter().all(|&c| c == b'0') && !matches!(fraction.len(), 0 | 3);
    let written = len > 0 && fraction.is_none_or(is_digits);
    let digits = sign + len;
    if exponent.is_empty() {
        let is_lost = decimal(whole).map_or(true, |id| id >= EXACT);
        return (written && fraction.is_some_and(is_whole))
            .then_some(DecimalId { digits, is_lost });
    }
    (written && is_digits(exponent)).then_some(DecimalId {
        digits,
        is_lost: true,
    })
}

/// An identifier read as a decimal integer that fits in an `i64`, a negative one with a
/// leading `-`. Its digits start with a zero as those of [`unsigned`] do; `-0` is 0.
pub(super) fn signed(b: &[u8], zeros: bool) -> Result<i64, ProblemKind> {
    let (negative, digits) = match b.strip_prefix(b"-") {
        Some(digits) if !digits.is_empty() => (true, digits),
        _ => (false, b),
    };
    let magnitude = unsigned(digits, zeros).map_err(|e| match e {
        ProblemKind::TooLarge => ProblemKind::OutsideI64,
        e => e,
    })?;
    signed_of(negative, magnitude).ok_or(ProblemKind::OutsideI64)
}

/// The integer of this sign and magnitude, when an `i64` holds it.
pub(super) fn signed_of(negative: bool, magnitude: u64) -> Option<i64> {
    if negative {
        0_i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    }
}

pub(super) fn hex(b: &[u8]) -> Result<u64, ProblemKind> {
    if b.is_empty() {
        return Err(ProblemKind::Empty);
    }
    let digits = b
        .strip_prefix(b"0x")
        .or_else(|| b.strip_prefix(b"0X"))
        .unwrap_or(b);
    if digits.is_empty() {
        return Err(ProblemKind::NotHex);
    }
    let mut value = 0_u64;
    let mut overflow = false;
    for &c in digits {
        let d = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => return Err(ProblemKind::NotHex),
        };
        match value.checked_mul(16) {
            Some(v) => value = v | u64::from(d),
            None => overflow = true,
        }
    }
    if overflow {
        Err(ProblemKind::TooLarge)
    } else {
        Ok(value)
    }
}

pub(super) fn float(b: &[u8]) -> Result<f64, ProblemKind> {
    if b.is_empty() {
        return Err(ProblemKind::Empty);
    }
    std::str::from_utf8(b)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(ProblemKind::NotANumber)
}

/// Whether a 64-bit float cannot hold the integer of this magnitude: it has more
/// significant bits than a float's 53.
pub(crate) fn is_rounded(magnitude: u128) -> bool {
    u128::BITS - magnitude.leading_zeros() > 53 + magnitude.trailing_zeros()
}

/// Whether `b`, a weight read as `value`, is an integer that `value` is not.
pub(super) fn rounds(b: &[u8], value: f64) -> bool {
    // Below 2^53 a float holds every integer.
    if value.abs() < 9_007_199_254_740_992.0 {
        return false;
    }
    let digits = b.strip_prefix(b"-").or_else(|| b.strip_prefix(b"+"));
    let digits = digits.unwrap_or(b);
    if !is_digits(digits) {
        return false;
    }
    let magnitude = digits.iter().try_fold(0_u128, |v, &c| {
        v.checked_mul(10)?.checked_add(u128::from(c - b'0'))
    });
    magnitude.map_or_else(
        || {
            // A float is written with every digit of the integer that it is.
            let zeros = digits.iter().take_while(|&&c| c == b'0').count();
            format!("{:.0}", value.abs()).as_bytes() != &digits[zeros..]
        },
        is_rounded,
    )
}

/// What the lines of one part of the input counted. Line numbers are from 0, relative to
/// the part.
#[derive(Debug, Default)]
pub(super) struct Counts {
    pub(super) lines: u64,
    pub(super) invalid: u64,
    pub(super) leading_zeros: LeadingZeros,
    pub(super) but_for: ButFor,
    /// The invalid rows that have a word for no value at an end ([`ProblemKind::NoValue`]).
    pub(super) without_value: u64,
    /// Those that have nothing there ([`ProblemKind::Empty`]).
    pub(super) empty: u64,
    /// The cells of the columns used that have each value for none ([`Missing`]), of every line;
    /// empty where there is none.
    pub(super) missing_cells: Vec<u64>,
    pub(super) remarks: Remarks,
    pub(super) problems: Vec<Problem>,
}

/// What one part of the input gave.
#[derive(Debug)]
pub(super) struct Partial {
    pub(super) batch: Batch,
    /// Rows the batch holds without growing.
    room: usize,
    /// The fields of a line up to the last column used.
    fields: Vec<Field>,
    /// Whether the last line has a quote that nothing closes in it: its record may go on.
    open: bool,
    /// The place of the value for none that each cell of the last line has, of the columns used.
    missing: Vec<usize>,
    pub(super) counts: Counts,
    /// What its counts say beside the number of lines and rows.
    pub(super) say: Say,
}

impl Partial {
    /// Bytes held, with the room reserved.
    #[cfg(feature = "test-hooks")]
    pub(super) fn heap_bytes(&self) -> u64 {
        let missing = widen(self.missing.capacity() * size_of::<usize>());
        heap_bytes(&self.batch) + widen(self.fields.capacity() * size_of::<Field>()) + missing
    }

    /// Whether the row of a line of `len` bytes fits the batch without a buffer growing:
    /// a field of the line is at most as long as the line.
    fn fits(&self, len: usize) -> bool {
        let b = &self.batch;
        let strings = [&b.source, &b.target]
            .into_iter()
            .filter_map(|ids| match ids {
                Ids::String(s) => Some(s),
                Ids::Integer(_) | Ids::Signed(_) => None,
            })
            .chain(b.types.iter().flatten())
            .chain(&b.extra);
        b.len() < self.room && strings.into_iter().all(|s| s.has_room(len))
    }
}

/// A [`Layout`] compiled for the parsing loop.
#[derive(Debug)]
pub(super) struct CompiledLayout {
    delimiter: Option<u8>,
    /// Where the rows end.
    pub(super) records: Records,
    /// The fields of every row, and whether the header has them, or the first row.
    fields: usize,
    header: bool,
    /// How the identifiers of the source and of the target are read.
    ids: [IdType; 2],
    /// The values that are asked to stand for none.
    pub(super) missing: Missing,
    /// Whether the lines that [draw a rule](is_rule) are passed over.
    passes_rules: bool,
    /// Whether every word is an identifier, `NA` too: the caller asked for text.
    has_every_word: bool,
    /// [`Layout::codes`].
    codes: [Option<Codes>; 2],
    /// [`Layout::reads_zeros`].
    zeros: bool,
    /// Whether there may be something to say of a valid row ([`remark`](Self::remark)).
    remarks: bool,
    /// [`Layout::times`]; without a time column it is not used.
    times: Times,
    source: usize,
    target: usize,
    weight: Option<usize>,
    /// [`Layout::numbers`]; without a weight column it is not used.
    numbers: Numbers,
    /// Whether the identifiers of each end are decimals ([`IdsRead::decimal`](super::IdsRead)).
    decimal_ids: [bool; 2],
    time: Option<usize>,
    types: Option<[usize; 2]>,
    extra: Vec<usize>,
    /// [`Layout::empty`].
    empty: Vec<usize>,
    /// The columns `0..=` the highest used: the fields of a line kept.
    kept: usize,
    /// Message names of the columns used, by position.
    names: Vec<(usize, String)>,
    /// Keep at most this many problems per part (all are counted).
    max_problems: usize,
    /// The rows read 8 bytes at a time.
    fast: Option<FastRow>,
}

/// A rejected field: what, in which column, where.
type Reject = (ProblemKind, Option<usize>, Option<Range<usize>>);

impl CompiledLayout {
    pub(super) fn new(layout: &Layout, options: &TextOptions, tuning: &Tuning) -> Self {
        let used = [layout.source, layout.target]
            .into_iter()
            .chain(layout.weight)
            .chain(layout.time)
            .chain(layout.types.into_iter().flatten())
            .chain(layout.extra.iter().chain(&layout.empty).copied());
        let ids = layout.ids.each_ref().map(|ids| ids.read);
        let highest = used.clone().max().unwrap_or(0);
        let delimiter = match layout.delimiter {
            Delimiter::Byte(d) => Some(d),
            Delimiter::Auto | Delimiter::Whitespace => None,
        };
        Self {
            delimiter,
            records: Records::new(delimiter, tuning),
            fields: layout.columns,
            header: layout.header.is_some(),
            ids,
            missing: options.missing.clone(),
            passes_rules: layout.rules.is_some(),
            has_every_word: layout.ids_asked,
            codes: layout.codes,
            zeros: layout.reads_zeros(),
            remarks: layout.weight.is_some()
                || layout.times.is_some_and(|times| times != Times::Numbers)
                || ids.contains(&IdType::String)
                || layout.reads_zeros(),
            times: layout.times.unwrap_or(Times::Numbers),
            source: layout.source,
            target: layout.target,
            weight: layout.weight,
            numbers: layout.numbers.clone().unwrap_or_default(),
            decimal_ids: layout.ids.each_ref().map(|ids| ids.decimal.is_some()),
            time: layout.time,
            types: layout.types,
            extra: layout.extra.clone(),
            empty: layout.empty.clone(),
            kept: highest + 1,
            names: used.map(|i| (i, layout.column_name(i))).collect(),
            max_problems: options.max_problems,
            fast: FastRow::new(layout)
                .filter(|_| options.missing.is_empty() && layout.rules.is_none()),
        }
    }

    /// Leaves every row to the general parser.
    #[cfg(feature = "test-hooks")]
    pub(super) fn without_fast_rows(&mut self) {
        self.fast = None;
    }

    /// A batch with room for `rows` rows and, in each column of strings, `bytes` bytes.
    pub(super) fn empty_batch(&self, rows: usize, bytes: usize) -> Batch {
        let ids = |end: usize| match self.ids[end] {
            IdType::String => Ids::String(Strings::with_capacity(rows, bytes)),
            IdType::Signed => Ids::Signed(Vec::with_capacity(rows)),
            _ => Ids::Integer(Vec::with_capacity(rows)),
        };
        let strings = || Strings::with_capacity(rows, bytes);
        Batch {
            source: ids(0),
            target: ids(1),
            weight: self.weight.map(|_| Vec::with_capacity(rows)),
            time: self.time.map(|_| Vec::with_capacity(rows)),
            types: self.types.map(|types| types.map(|_| strings())),
            extra: self.extra.iter().map(|_| strings()).collect(),
        }
    }

    /// The most bytes the problems of a part of `lines` lines hold: each with its
    /// excerpt and its column's name; and its counts of the values for none.
    pub(super) fn problems_bytes(&self, lines: u64) -> u64 {
        let name = self.names.iter().map(|(_, n)| n.len()).max().unwrap_or(0);
        super::problems_bytes::<Problem>(lines, self.max_problems, EXCERPT + name)
            + self.missing_bytes()
    }

    /// A part with room for `rows` rows and, in each column of strings, `bytes` bytes.
    pub(super) fn partial(&self, rows: usize, bytes: usize) -> Partial {
        Partial {
            batch: self.empty_batch(rows, bytes),
            room: rows,
            fields: Vec::with_capacity(self.kept),
            open: false,
            missing: Vec::with_capacity(self.missing_columns()),
            counts: Counts::default(),
            say: Say::All(None),
        }
    }

    /// The bytes [`partial`](Self::partial) allocates for `rows` and `bytes`.
    pub(super) fn partial_bytes(&self, rows: usize, bytes: usize) -> u64 {
        let strings = self.string_columns();
        let numbers = 2 - self.text_ends() + self.weight.iter().count() + self.time.iter().count();
        let string = rows * size_of::<usize>() + bytes;
        let missing = self.missing_columns() * size_of::<usize>();
        widen(strings * string + numbers * rows * 8 + self.kept * size_of::<Field>() + missing)
    }

    /// The columns whose cells may have a value for none.
    fn missing_columns(&self) -> usize {
        match self.missing.is_empty() {
            true => 0,
            false => self.names.len(),
        }
    }

    /// The bytes of the counts of a part for each value for none.
    pub(super) fn missing_bytes(&self) -> u64 {
        widen(self.missing.values().len() * size_of::<u64>())
    }

    /// The ends of the edges whose identifiers are text.
    fn text_ends(&self) -> usize {
        self.ids
            .iter()
            .filter(|&&ids| ids == IdType::String)
            .count()
    }

    /// The columns of a batch that hold strings.
    pub(super) fn string_columns(&self) -> usize {
        self.text_ends() + 2 * self.types.iter().count() + self.extra.len()
    }

    /// The valid rows of `text`, whole lines, and what its lines count, parsed a row at a
    /// time in [`checking_bytes`](Self::checking_bytes).
    pub(super) fn check(&self, text: &[u8]) -> (u64, Counts) {
        let mut part = self.partial(1, text.len().min(self.records.limit));
        let (mut rows, mut at) = (0, 0);
        while at < text.len() {
            at += self.parse_lines(&text[at..], &mut part);
            rows += widen(part.batch.len());
            truncate(&mut part.batch, 0);
        }
        (rows, part.counts)
    }

    /// What [`check`](Self::check) holds.
    pub(super) fn checking_bytes(&self, text: &[u8]) -> u64 {
        let lines = widen(text.split(|&b| b == b'\n').count());
        let longest = text.len().min(self.records.limit);
        self.partial_bytes(1, longest) + self.problems_bytes(lines)
    }

    /// Parses `text`, whole lines the last of which may lack its line end, then counts
    /// `overlong` as one more line, too long to have been read whole; gives each part to
    /// `each`, in order, a batch of at most `most` rows each.
    pub(super) fn parse(
        &self,
        text: &[u8],
        overlong: Option<&[u8]>,
        most: usize,
        mut each: impl FnMut(Partial),
    ) {
        // A row per line that holds a byte at most, and no column of strings longer than
        // the text: no buffer grows. Blank lines hold no row, so text of line ends alone
        // (a few bytes of a compressed input) reserves none.
        let (mut lines, mut rest) = (0, text);
        while !rest.is_empty() {
            let end = find(b'\n', rest).unwrap_or(rest.len());
            lines += usize::from(!matches!(&rest[..end], [] | [b'\r']));
            rest = rest.get(end + 1..).unwrap_or_default();
        }
        let room = lines.clamp(1, most.max(1));
        let mut at = 0;
        loop {
            let rest = &text[at..];
            let mut part = self.partial(room, rest.len());
            at += self.parse_lines(rest, &mut part);
            if at == text.len() {
                if let Some(text) = overlong {
                    self.overlong(&mut part, text);
                }
                each(part);
                return;
            }
            each(part);
        }
    }

    /// Parses the whole lines of `text` into `part`, the last of which may lack its line
    /// end, until the row of the next line might not fit the batch's room
    /// ([`Partial::fits`]). Returns the bytes of `text` parsed.
    pub(super) fn parse_lines(&self, text: &[u8], part: &mut Partial) -> usize {
        let mut at = 0;
        while at < text.len() {
            at += self.fast_rows(&text[at..], part);
            let rest = &text[at..];
            if rest.is_empty() {
                break;
            }
            // Where the first line ends, until a quote in it says that the record goes on.
            let mut len = find(b'\n', rest).map_or(rest.len(), |k| k + 1);
            let mut is_line = true;
            let line_no = part.counts.lines;
            let raw = loop {
                let raw = rest[..len].strip_suffix(b"\n").unwrap_or(&rest[..len]);
                if raw.len() > self.records.limit {
                    let limit = self.records.limit;
                    let too_long = (ProblemKind::LineTooLong { limit }, None, None);
                    self.reject(part, line_no, too_long, &raw[..limit]);
                    break raw;
                }
                let line = raw.strip_suffix(b"\r").unwrap_or(raw);
                if is_empty(line, self.delimiter) {
                    break raw;
                }
                if self.passes_rules && is_rule(line, self.delimiter) {
                    let remarks = &mut part.counts.remarks;
                    remarks.rules += 1;
                    remarks.first_rule.get_or_insert(line_no);
                    break raw;
                }
                if !part.fits(line.len()) {
                    return at;
                }
                let rows = part.batch.len();
                let row = self.row(line, part);
                if part.open && is_line {
                    is_line = false;
                    if let End::At(end) = self.records.end(rest, true)
                        && end > len
                    {
                        truncate(&mut part.batch, rows);
                        len = end;
                        continue;
                    }
                }
                for &value in &part.missing {
                    let cells = &mut part.counts.missing_cells;
                    if cells.is_empty() {
                        *cells = vec![0; self.missing.values().len()];
                    }
                    cells[value] += 1;
                }
                match row {
                    Ok(()) if self.remarks => self.remark(line, part),
                    Ok(()) => {}
                    Err(reject) => {
                        if reject.0 == ProblemKind::LeadingZero {
                            let zeros = &mut part.counts.leading_zeros;
                            zeros.rows += 1;
                            zeros.identifiers += self.leading_zeros(line, &part.fields);
                        }
                        truncate(&mut part.batch, rows);
                        self.reject(part, line_no, reject, line);
                    }
                }
                break raw;
            };
            part.counts.lines += if is_line { 1 } else { lines_of(raw) };
            at += len;
        }
        at
    }

    /// Parses the lines at the start of `text` into `part` 8 bytes at a time, until the batch
    /// is full or a line is one for the general parser. Returns the bytes of `text` parsed.
    fn fast_rows(&self, text: &[u8], part: &mut Partial) -> usize {
        let Some(fast) = &self.fast else { return 0 };
        let first = part.batch.len();
        let within = (part.room - first, self.records.limit);
        let (rows, at) = fast.rows(text, within, &mut part.batch);
        truncate(&mut part.batch, first + rows);
        part.counts.lines += widen(rows);
        at
    }

    /// Counts `text` as one more record of `part`, too long to have been read whole.
    pub(super) fn overlong(&self, part: &mut Partial, text: &[u8]) {
        let line_no = part.counts.lines;
        part.counts.lines += lines_of(text);
        self.reject(
            part,
            line_no,
            (
                ProblemKind::LineTooLong {
                    limit: self.records.limit,
                },
                None,
                None,
            ),
            &text[..text.len().min(self.records.limit)],
        );
    }

    fn reject(&self, part: &mut Partial, line: u64, reject: Reject, text: &[u8]) {
        let (kind, column, span) = reject;
        let counts = &mut part.counts;
        counts.invalid += 1;
        counts.without_value += u64::from(kind == ProblemKind::NoValue);
        counts.empty += u64::from(kind == ProblemKind::Empty);
        let but_for = self.but_for(column, text, &part.fields);
        counts.but_for += but_for;
        let most = part.say.problems(self.max_problems);
        if counts.problems.len() < most {
            super::grow_within(&mut counts.problems, 1, most);
            let named = |i| self.names.iter().find(|&&(c, _)| c == i);
            // Of a record of several lines, the one where the fault is.
            let (before, rest) = text.split_at(span.as_ref().map_or(0, |span| span.start));
            let start = memrchr(b'\n', before).map_or(0, |k| k + 1);
            let end = memchr(b'\n', rest).map_or(text.len(), |k| before.len() + k);
            counts.problems.push(Problem {
                line: line + lines_of(before) - 1,
                kind,
                column: column.and_then(named).map(|(_, n)| n.clone()),
                span: span.map(|span| span.start - start..span.end.min(end) - start),
                excerpt: text[start..end.min(start + EXCERPT)].to_vec(),
                row_without: but_for.weight + but_for.time > 0,
            });
        }
    }

    /// What `line`, whose field in `column` is refused, is a row but for: the identifiers are read
    /// first, then the weight, the time and the types.
    fn but_for(&self, column: Option<usize>, line: &[u8], fields: &[Field]) -> ButFor {
        let Some(column) = column else {
            return ButFor::default();
        };
        let value = |at: usize| fields[at].value(line);
        let has_weight = || {
            let is_number = |at| {
                self.numbers
                    .plain(value(at))
                    .and_then(|b| float(&b))
                    .is_ok()
            };
            self.weight.is_none_or(is_number)
        };
        let has_time = || (self.time).is_none_or(|at| time::parse(value(at), self.times).is_ok());
        let has_types = || {
            let mut types = self.types.into_iter().flatten();
            types.all(|at| type_of_node(value(at)).is_ok())
        };
        let ends = [self.source, self.target];
        let (mut text, mut signed_ids) = (false, false);
        if ends.contains(&column) && has_weight() && has_time() && has_types() {
            text = ends.iter().all(|&at| !value(at).is_empty());
            signed_ids = (ends.iter().zip(self.decimal_ids)).all(|(&at, is_decimal)| {
                let field = match is_decimal {
                    true => fields[at].integer(line),
                    false => Ok(fields[at]),
                };
                field.is_ok_and(|field| signed(field.value(line), true).is_ok())
            });
        }
        let is_it = |other: Option<usize>| other == Some(column);
        ButFor {
            text: text.into(),
            signed: signed_ids.into(),
            weight: (is_it(self.weight) && has_time() && has_types()).into(),
            time: (is_it(self.time) && has_types()).into(),
            types: (self.types.is_some_and(|types| types.contains(&column))).into(),
        }
    }

    /// Counts what there is to say of the row of `line`, the last of the batch.
    fn remark(&self, line: &[u8], part: &mut Partial) {
        let Partial {
            batch,
            fields,
            counts,
            say,
            ..
        } = part;
        if let Some(kinds) = say.only() {
            let row = batch.len() - 1;
            let mut ends = [&batch.source, &batch.target].into_iter().enumerate();
            let fits = |(end, ids): (usize, &Ids)| {
                kinds[end].accepts(self.ids[end].column(), ids.keys().key(row))
            };
            if !ends.all(fits) {
                return;
            }
        }
        let remarks = &mut counts.remarks;
        if let Some(c) = self.time {
            let value = fields[c].value(line);
            remarks.truncated_times += u64::from(time::is_truncated(value, self.times));
        }
        if let (Some(c), Some(&w)) = (self.weight, batch.weight.as_ref().and_then(|w| w.last())) {
            let number = self.numbers.plain(fields[c].value(line));
            remarks.rounded_weights += u64::from(number.is_ok_and(|b| rounds(&b, w)));
        }
        if self.zeros {
            remarks.leading_zeros += self.leading_zeros(line, fields);
        }
        if !self.has_every_word && self.codes != [None; 2] {
            for column in [self.source, self.target] {
                let id = fields[column].value(line);
                if is_none(id) {
                    remarks.missing_as_nodes += 1;
                    remarks.first_missing.get_or_insert(Word::of(id));
                }
            }
        }
        if self.text_ends() > 0 && !line.is_ascii() {
            let not_utf8 =
                |ids, id: &[u8]| ids == IdType::String && std::str::from_utf8(id).is_err();
            let found = self.identifiers(line, fields, not_utf8);
            remarks.not_utf8 += found;
            if found > 0 {
                remarks.not_utf8_line.get_or_insert(counts.lines);
            }
        }
    }

    /// Appends the row of `line` to the batch of `part`; on error, may leave some of it there.
    fn row(&self, line: &[u8], part: &mut Partial) -> Result<(), Reject> {
        let Partial {
            batch,
            fields,
            open,
            missing,
            ..
        } = part;
        missing.clear();
        // The fields up to the highest column used, so that a line of many fields
        // holds no more: `fields` never grows past its first room.
        fields.clear();
        let mut found = 0;
        let split = each_field(line, self.delimiter, |field| {
            if found < self.kept {
                fields.push(field);
            }
            found += 1;
        });
        *open = !matches!(split, Ok(false));
        split.map_err(|(kind, span)| (kind, None, Some(span)))?;
        if found != self.fields {
            let kind = if self.header {
                ProblemKind::FieldsNotHeader {
                    found,
                    header: self.fields,
                }
            } else {
                ProblemKind::FieldsNotFirst {
                    found,
                    first: self.fields,
                }
            };
            return Err((kind, None, None));
        }
        if !self.missing.is_empty() {
            for (column, field) in fields.iter_mut().enumerate() {
                if let Some(value) = self.missing.place_of(*field, line) {
                    field.end = field.start;
                    let is_used = self.names.iter().any(|&(used, _)| used == column);
                    missing.extend(is_used.then_some(value));
                }
            }
        }
        let at = |column: usize, kind: ProblemKind| {
            let field = fields[column];
            (kind, Some(column), Some(field.start..field.end))
        };
        for &c in &self.empty {
            if !fields[c].value(line).is_empty() {
                return Err(at(c, ProblemKind::NoName));
            }
        }
        let ends = [
            (self.source, &mut batch.source),
            (self.target, &mut batch.target),
        ];
        for (end, (column, ids)) in ends.into_iter().enumerate() {
            let field = match self.decimal_ids[end] {
                true => fields[column].integer(line),
                false => Ok(fields[column]),
            };
            (field.and_then(|field| self.id(line, field, end, ids)))
                .map_err(|kind| at(column, kind))?;
        }
        if let (Some(c), Some(out)) = (self.weight, batch.weight.as_mut()) {
            let number = self.numbers.plain(fields[c].value(line));
            out.push(number.and_then(|b| float(&b)).map_err(|k| at(c, k))?);
        }
        if let (Some(c), Some(out)) = (self.time, batch.time.as_mut()) {
            out.push(time::parse(fields[c].value(line), self.times).map_err(|k| at(c, k))?);
        }
        let types = self.types.into_iter().flatten();
        for (c, out) in types.zip(batch.types.iter_mut().flatten()) {
            type_of_node(fields[c].value(line)).map_err(|k| at(c, k))?;
            out.push(line, fields[c]);
        }
        for (&c, out) in self.extra.iter().zip(&mut batch.extra) {
            out.push(line, fields[c]);
        }
        Ok(())
    }

    /// The identifiers of `line` that start with a zero.
    fn leading_zeros(&self, line: &[u8], fields: &[Field]) -> u64 {
        self.identifiers(line, fields, |ids, id| {
            ids != IdType::String && starts_with_zero(id)
        })
    }

    /// How many of the source and the target of `line` are `such`, given how each is read.
    fn identifiers(
        &self,
        line: &[u8],
        fields: &[Field],
        such: impl Fn(IdType, &[u8]) -> bool,
    ) -> u64 {
        let ends = [self.source, self.target].into_iter().zip(self.ids);
        widen(
            ends.filter(|&(c, ids)| such(ids, fields[c].value(line)))
                .count(),
        )
    }

    /// Appends the identifier in `field`, of the source or the target by `end`, to `out`.
    #[inline(always)]
    fn id(&self, line: &[u8], field: Field, end: usize, out: &mut Ids) -> Result<(), ProblemKind> {
        let id = field.value(line);
        let no_value = |kind| match !id.is_empty() && is_none(id) {
            true => ProblemKind::NoValue,
            false => kind,
        };
        match out {
            Ids::Integer(ids) => ids.push(match self.ids[end] {
                IdType::Hex => hex(id).map_err(no_value)?,
                _ => unsigned(id, self.zeros).map_err(|e| match signed(id, self.zeros) {
                    Ok(_) => ProblemKind::Negative,
                    Err(ProblemKind::LeadingZero) => ProblemKind::LeadingZero,
                    Err(_) => no_value(e),
                })?,
            }),
            Ids::Signed(ids) => ids.push(signed(id, self.zeros).map_err(no_value)?),
            Ids::String(ids) => {
                if is_none(id) && !self.is_a_node(end, Cell::of(field, line)) {
                    return Err(no_value(ProblemKind::Empty));
                }
                ids.push(line, field);
            }
        }
        Ok(())
    }

    /// Whether `cell`, a word for no value at the source or the target by `end`, is a node.
    fn is_a_node(&self, end: usize, cell: Cell<'_>) -> bool {
        let is_code = || self.codes[end].is_some_and(|codes| codes.has(cell));
        !cell.value.is_empty() && (self.has_every_word || is_code())
    }
}

/// Bytes `batch` holds, with the room reserved.
#[cfg(feature = "test-hooks")]
fn heap_bytes(batch: &Batch) -> u64 {
    let ids = |ids: &Ids| match ids {
        Ids::Integer(v) => v.capacity() * 8,
        Ids::Signed(v) => v.capacity() * 8,
        Ids::String(s) => s.held_bytes(),
    };
    let numbers = batch.weight.as_ref().map_or(0, Vec::capacity)
        + batch.time.as_ref().map_or(0, Vec::capacity);
    let strings: usize = (batch.types.iter().flatten())
        .chain(&batch.extra)
        .map(Strings::held_bytes)
        .sum();
    widen(ids(&batch.source) + ids(&batch.target) + numbers * 8 + strings)
}

/// Cuts every column of `batch` back to `rows` rows.
pub(super) fn truncate(batch: &mut Batch, rows: usize) {
    batch.source.truncate(rows);
    batch.target.truncate(rows);
    if let Some(column) = batch.weight.as_mut() {
        column.truncate(rows);
    }
    if let Some(column) = batch.time.as_mut() {
        column.truncate(rows);
    }
    for column in batch.types.iter_mut().flatten().chain(&mut batch.extra) {
        column.truncate(rows);
    }
}
