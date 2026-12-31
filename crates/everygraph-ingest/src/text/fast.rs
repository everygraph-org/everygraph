// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rows that files have most, read 8 bytes at a time.
//!
//! [`FastRow`] reads a row in one pass over its bytes, with no search for the end of its line
//! first. It takes a row only where the general parser (module `parse`) gives the same values
//! and has nothing to say of them, and it refuses every other: a field that starts with a
//! quote, an identifier that starts with a zero, a word for no value, a wrong number of fields, any
//! value that is not valid and, in a read that remarks on its rows, a weight or a time with more
//! digits than it keeps. The general parser then reads that line, so what a row of text means, and
//! what is said of it, is written there alone.

use std::ops::Range;

use super::missing::is_none;
use super::output::type_of_node;
use super::parse::{float, hex, is_blank, signed_of};
use super::rounded::is_rounded;
use super::{Batch, Decimal, Delimiter, IdType, Ids, Layout, Strings, Times, time};

/// A byte in each of the 8 places of a word.
const fn all(byte: u8) -> u64 {
    u64::from_ne_bytes([byte; 8])
}

/// The high bit of each byte.
const HIGH: u64 = all(0x80);

/// The 8 bytes of `text` from `at`, the first in the lowest place.
#[inline]
fn word(text: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*text.get(at..)?.first_chunk()?))
}

/// The place of the lowest marked byte of `marks`, whose bytes are 0 or have their high bit
/// set; 8 when there is none.
#[inline]
fn first(marks: u64) -> usize {
    (marks.trailing_zeros() / 8) as usize
}

/// Where the first of `bytes` is in `text`.
#[inline]
pub(super) fn find_any<const N: usize>(bytes: [u8; N], text: &[u8]) -> Option<usize> {
    let (words, rest) = text.as_chunks::<8>();
    for (k, word) in words.iter().enumerate() {
        let word = u64::from_le_bytes(*word);
        // A byte is marked when it is one of `bytes`; a borrow may mark another too, but only
        // one that comes after.
        let marks = bytes.iter().fold(0, |marks, &byte| {
            let same = word ^ all(byte);
            marks | same.wrapping_sub(all(1)) & !same
        }) & HIGH;
        if marks != 0 {
            return Some(8 * k + first(marks));
        }
    }
    let at = rest.iter().position(|b| bytes.contains(b))?;
    Some(8 * words.len() + at)
}

/// The number of digits at the start of `word`.
#[inline]
fn digits(word: u64) -> usize {
    // A digit is 0 to 9 here, and 0x76 and more stays below 0x80; a carry out of a byte that
    // is no digit reaches only those after it.
    let x = word ^ all(b'0');
    first((x.wrapping_add(all(0x76)) | x) & HIGH)
}

/// The value of the `n` digits, 1 to 8, at the start of `word`: pairs of digits, then pairs of
/// those, then the two halves.
#[inline]
fn value(word: u64, n: usize) -> u64 {
    let x = (word & all(0x0F)) << (64 - 8 * n);
    let x = x.wrapping_mul(10 << 8 | 1) >> 8;
    let x = (x & 0x00FF_00FF_00FF_00FF).wrapping_mul(100 << 16 | 1) >> 16;
    (x & 0x0000_FFFF_0000_FFFF).wrapping_mul(10_000 << 32 | 1) >> 32
}

const POWERS: [u64; 9] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
];

/// The decimal integer below 2^64 at `at` that starts with no zero, unless it is 0, and where
/// it ends. `None` too when fewer than 8 bytes follow its last whole word.
#[inline(always)]
fn integer(text: &[u8], at: usize) -> Option<(u64, usize)> {
    let start = word(text, at)?;
    let n = digits(start);
    if n == 0 || (n > 1 && text[at] == b'0') {
        return None;
    }
    let (id, end) = (value(start, n), at + n);
    if n < 8 {
        Some((id, end))
    } else {
        more_digits(text, id, end)
    }
}

/// The integer whose first 8 digits are `whole`, and the others from `at`: as [`integer`].
#[inline(never)]
fn more_digits(text: &[u8], mut whole: u64, mut at: usize) -> Option<(u64, usize)> {
    loop {
        let next = word(text, at)?;
        let n = digits(next);
        if n == 0 {
            return Some((whole, at));
        }
        whole = whole.checked_mul(POWERS[n])?.checked_add(value(next, n))?;
        at += n;
        if n < 8 {
            return Some((whole, at));
        }
    }
}

/// As [`integer`], one that fits in an `i64`, after a `-` when it is negative.
#[inline(always)]
fn signed(text: &[u8], at: usize) -> Option<(i64, usize)> {
    let negative = text.get(at) == Some(&b'-');
    let (magnitude, end) = integer(text, at + usize::from(negative))?;
    Some((signed_of(negative, magnitude)?, end))
}

/// What a column that is read, and holds no identifier, becomes.
#[derive(Clone, Copy, Debug)]
enum Role {
    Weight,
    Time,
    /// The type of node of this end.
    Type(usize),
    /// This one of [`Batch::extra`].
    Extra(usize),
    /// None: it has no value ([`Layout::empty`]).
    Empty,
}

/// The columns of a [`Batch`] that hold no identifier.
struct Values<'b> {
    weight: &'b mut Option<Vec<f64>>,
    time: &'b mut Option<Vec<i64>>,
    types: &'b mut Option<[Strings; 2]>,
    extra: &'b mut [Strings],
    /// Whether the read remarks on its rows.
    remarks: bool,
}

/// The most columns of a [`FastRow`], whose memory no ledger holds.
const COLUMNS: usize = 256;

/// The rows of a [`Layout`] that are read 8 bytes at a time.
#[derive(Debug)]
pub(super) struct FastRow {
    /// The byte between fields; runs of blanks when `None`.
    delimiter: Option<u8>,
    /// The columns of the identifiers in their order, and whether the target comes first.
    ids: [usize; 2],
    target_first: bool,
    id: IdType,
    times: Times,
    /// Whether a mark in a number is for the general parser: the first rows did not say what it
    /// is.
    unmarked: bool,
    /// What each column becomes; `None` for one that is not read, and for an identifier.
    roles: Vec<Option<Role>>,
}

impl FastRow {
    /// The rows of `layout`; `None` where the general parser reads every row: a column has two
    /// roles, the identifiers of the two ends are of two types, the delimiter may be in a
    /// number, the numbers have a decimal comma, the identifiers a fraction, or there are more
    /// than [`COLUMNS`].
    pub(super) fn new(layout: &Layout) -> Option<Self> {
        let decimal = layout.numbers.as_ref().map(|numbers| numbers.decimal);
        if layout.columns > COLUMNS
            || layout.ids.iter().any(|ids| ids.decimal.is_some())
            || layout.ids[0].read != layout.ids[1].read
            || decimal == Some(Some(Decimal::Comma))
        {
            return None;
        }
        let delimiter = match layout.delimiter {
            Delimiter::Byte(d) if d.is_ascii_digit() || b"-\"\r\n".contains(&d) => {
                return None;
            }
            Delimiter::Byte(d) => Some(d),
            Delimiter::Auto | Delimiter::Whitespace => None,
        };
        let (source, target) = (layout.source, layout.target);
        let mut roles = vec![None; layout.columns];
        let extra = layout.extra.iter().enumerate();
        let types = layout.types.into_iter().flatten().enumerate();
        let empty = layout.empty.iter().map(|&c| (c, Role::Empty));
        let read = (layout.weight.map(|c| (c, Role::Weight)).into_iter())
            .chain(layout.time.map(|c| (c, Role::Time)))
            .chain(types.map(|(end, c)| (c, Role::Type(end))))
            .chain(extra.map(|(k, &c)| (c, Role::Extra(k))))
            .chain(empty);
        for (column, role) in read {
            if column == source || column == target || roles[column].replace(role).is_some() {
                return None;
            }
        }
        (source != target).then_some(Self {
            delimiter,
            ids: [source.min(target), source.max(target)],
            target_first: target < source,
            id: layout.ids[0].read,
            times: layout.times.unwrap_or(Times::Numbers),
            unmarked: decimal == Some(None),
            roles,
        })
    }

    /// Appends to `batch` the rows of the lines at the start of `text`, `most` at the most and
    /// of `longest` bytes each, up to the first line that the general parser is to read: a part
    /// of that row may then be in `batch`, where no column of strings grows. `remarks` says whether
    /// the read remarks on its rows. Returns the rows, and the bytes of their lines.
    pub(super) fn rows(
        &self,
        text: &[u8],
        (most, longest): (usize, usize),
        remarks: bool,
        batch: &mut Batch,
    ) -> (usize, usize) {
        let Batch {
            source,
            target,
            weight,
            time,
            types,
            extra,
        } = batch;
        let mut values = Values {
            weight,
            time,
            types,
            extra,
            remarks,
        };
        let ids = if self.target_first {
            (target, source)
        } else {
            (source, target)
        };
        let within = (text, most, longest);
        // A loop for each type of identifier, chosen once.
        match ids {
            (Ids::Integer(a), Ids::Integer(b)) if self.id == IdType::Hex => {
                self.lines(within, (a, b), &mut values, Self::hex_id)
            }
            (Ids::Integer(a), Ids::Integer(b)) => {
                self.lines(within, (a, b), &mut values, Self::integer_id)
            }
            (Ids::Signed(a), Ids::Signed(b)) => {
                self.lines(within, (a, b), &mut values, Self::signed_id)
            }
            (Ids::String(a), Ids::String(b)) => {
                self.lines(within, (a, b), &mut values, Self::string_id)
            }
            _ => (0, 0),
        }
    }

    #[inline(always)]
    fn integer_id(&self, text: &[u8], at: usize, ids: &mut Vec<u64>) -> Option<usize> {
        let (id, end) = integer(text, at)?;
        ids.push(id);
        Some(end)
    }

    #[inline(always)]
    fn signed_id(&self, text: &[u8], at: usize, ids: &mut Vec<i64>) -> Option<usize> {
        let (id, end) = signed(text, at)?;
        ids.push(id);
        Some(end)
    }

    fn hex_id(&self, text: &[u8], at: usize, ids: &mut Vec<u64>) -> Option<usize> {
        let field = self.field(text, at)?;
        ids.push(hex(&text[field.clone()]).ok()?);
        Some(field.end)
    }

    #[inline(always)]
    fn string_id(&self, text: &[u8], at: usize, ids: &mut Strings) -> Option<usize> {
        let field = self.field(text, at)?;
        let id = &text[field.clone()];
        if is_none(id) || !(id.is_ascii() || std::str::from_utf8(id).is_ok()) {
            return None;
        }
        push(ids, id)?;
        Some(field.end)
    }

    /// [`rows`](Self::rows), whose identifiers `id` appends to the first or the second of
    /// `ids`: it is given where the field starts, and returns where it ends.
    #[inline]
    fn lines<I>(
        &self,
        (text, most, longest): (&[u8], usize, usize),
        (first, second): (&mut I, &mut I),
        values: &mut Values<'_>,
        id: impl Fn(&Self, &[u8], usize, &mut I) -> Option<usize>,
    ) -> (usize, usize) {
        let [a, b] = self.ids;
        let (before, between, after) = (
            &self.roles[..a],
            &self.roles[a + 1..b],
            &self.roles[b + 1..],
        );
        let mut row = |mut at: usize| {
            at = self.blanks(text, at)?;
            for &role in before {
                at = self.next(text, self.value(role, text, at, values)?)?;
            }
            at = self.next(text, id(self, text, at, first)?)?;
            for &role in between {
                at = self.next(text, self.value(role, text, at, values)?)?;
            }
            at = id(self, text, at, second)?;
            for &role in after {
                at = self.value(role, text, self.next(text, at)?, values)?;
            }
            self.end(text, at)
        };
        let (mut rows, mut at) = (0, 0);
        while rows < most
            && let Some(next) = row(at)
            // The line, without its end.
            && next - at - 1 <= longest
        {
            at = next;
            rows += 1;
        }
        (rows, at)
    }

    /// Appends the field at `at` to the column of `role`, if it has one, and returns where it
    /// ends.
    fn value(
        &self,
        role: Option<Role>,
        text: &[u8],
        at: usize,
        values: &mut Values<'_>,
    ) -> Option<usize> {
        let Some(role) = role else {
            return Some(at + self.field_len(&text[at..])?);
        };
        if let (Role::Time, Times::Numbers) = (role, self.times) {
            let (time, end) = signed(text, at)?;
            values.time.as_mut()?.push(time);
            return Some(end);
        }
        let field = self.field(text, at)?;
        let written = &text[field.clone()];
        match role {
            Role::Weight => {
                let weight = self.weight(written)?;
                if values.remarks && is_rounded(written, weight) {
                    return None;
                }
                values.weight.as_mut()?.push(weight);
            }
            Role::Time => {
                let time = time::parse(written, self.times).ok()?;
                if values.remarks && time::is_truncated(written, self.times) {
                    return None;
                }
                values.time.as_mut()?.push(time);
            }
            Role::Type(end) => {
                type_of_node(written).ok()?;
                push(&mut values.types.as_mut()?[end], written)?;
            }
            Role::Extra(k) => push(&mut values.extra[k], written)?,
            Role::Empty if written.is_empty() => {}
            Role::Empty => return None,
        }
        Some(field.end)
    }

    /// The weight that `written` is.
    fn weight(&self, written: &[u8]) -> Option<f64> {
        if self.unmarked && written.contains(&b'.') {
            return None;
        }
        float(written).ok()
    }

    /// The field at `at`, without the blanks after it, when no quote starts it.
    #[inline(always)]
    fn field(&self, text: &[u8], at: usize) -> Option<Range<usize>> {
        let rest = &text[at..];
        let mut field = &rest[..self.field_len(rest)?];
        if rest[field.len()] == b'\n' {
            field = field.strip_suffix(b"\r").unwrap_or(field);
        }
        while let [before @ .., b] = field
            && is_blank(*b)
        {
            field = before;
        }
        Some(at..at + field.len())
    }

    /// The bytes before the delimiter or the line end that is after the field at the start of
    /// `rest`, when no quote starts it, and no brace between blanks.
    #[inline(always)]
    fn field_len(&self, rest: &[u8]) -> Option<usize> {
        match rest.first() {
            Some(b'"') => return None,
            Some(b'{') if self.delimiter.is_none() => return None,
            _ => {}
        }
        match self.delimiter {
            Some(delimiter) => find_any([delimiter, b'\n'], rest),
            None => find_any(*b" \t\n", rest),
        }
    }

    /// Where the blanks from `at` end; a tab between fields is none.
    #[inline(always)]
    fn blanks(&self, text: &[u8], mut at: usize) -> Option<usize> {
        loop {
            match *text.get(at)? {
                b if is_blank(b) && Some(b) != self.delimiter => at += 1,
                _ => return Some(at),
            }
        }
    }

    /// Where the field after the one that ends at `at` starts; `None` when that one is the last
    /// of its line, or not only blanks are between the two.
    #[inline(always)]
    fn next(&self, text: &[u8], at: usize) -> Option<usize> {
        let next = self.blanks(text, at)?;
        match self.delimiter {
            Some(delimiter) if text[next] == delimiter => self.blanks(text, next + 1),
            None if next > at && !matches!(text[next], b'\r' | b'\n') => Some(next),
            _ => None,
        }
    }

    /// Where the line after the one whose last field ends at `at` starts; `None` when more than
    /// blanks follow the field.
    #[inline(always)]
    fn end(&self, text: &[u8], at: usize) -> Option<usize> {
        let at = self.blanks(text, at)?;
        match text[at..] {
            [b'\n', ..] => Some(at + 1),
            [b'\r', b'\n', ..] => Some(at + 2),
            _ => None,
        }
    }
}

/// Appends `value` to `strings` when it has room.
#[inline]
fn push(strings: &mut Strings, value: &[u8]) -> Option<()> {
    strings
        .has_room(value.len())
        .then(|| strings.push_bytes(value))
}

#[cfg(test)]
mod tests {
    use everygraph_core::{Memory, MemorySource};
    use proptest::prelude::*;

    use super::super::{TextOptions, TextReader};
    use super::*;

    /// Every byte in every place of a word, after digits and before them.
    #[test]
    fn a_number_ends_at_the_first_byte_that_is_no_digit() {
        for place in 0..16 {
            for byte in 0..=u8::MAX {
                let mut text = *b"12345678901234567890123456";
                text[place] = byte;
                let end = text.iter().position(|b| !b.is_ascii_digit());
                let digits = std::str::from_utf8(&text[..end.unwrap_or(text.len())]).unwrap();
                let expected = (digits.parse().ok())
                    .filter(|_| digits.len() == 1 || !digits.starts_with('0'))
                    .map(|value: u64| (value, digits.len()));
                // Without an end there are 26 digits, more than a `u64` has.
                assert_eq!(integer(&text, 0), expected, "{byte} at {place}");
            }
        }
    }

    #[test]
    fn integers_of_every_length_are_read_up_to_the_largest() {
        let mut values = vec![0, u64::MAX, u64::MAX - 1, i64::MAX.unsigned_abs()];
        values.extend((0..20).flat_map(|n| [10_u64.pow(n) - 1, 10_u64.pow(n)]));
        for value in values {
            let text = format!("x{value}\t       ");
            let end = text.find('\t').unwrap();
            assert_eq!(integer(text.as_bytes(), 1), Some((value, end)));
            let text = format!("-{value}\t       ");
            let negative = 0_i64.checked_sub_unsigned(value).map(|v| (v, end));
            assert_eq!(signed(text.as_bytes(), 0), negative);
        }
        for text in [
            "18446744073709551616",
            "99999999999999999999",
            "00",
            "01",
            "",
            "+1",
        ] {
            assert_eq!(integer(format!("{text}\t       ").as_bytes(), 0), None);
        }
        assert_eq!(signed(b"9223372036854775808\t       ", 0), None);
        assert_eq!(signed(b"--1\t       ", 0), None);
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(256))]

        #[test]
        fn a_byte_is_found_where_it_is_first(
            text in proptest::collection::vec(
                proptest::sample::select(b"\x00\x01\t\n\x0b \x20\x21,-\x89\x8a\xff".to_vec()),
                0..40,
            )
        ) {
            let wanted = *b"\t\n ";
            let first = text.iter().position(|b| wanted.contains(b));
            prop_assert_eq!(find_any(wanted, &text), first);
        }
    }

    /// The lines of `rest` that are taken, of a text that starts with `head` and is read as
    /// `options` say; `None` where the general parser reads all.
    fn taken(head: &str, options: &TextOptions, rest: &[&str]) -> Option<Vec<bool>> {
        let source = MemorySource::new(head.as_bytes());
        let reader = TextReader::open_within(source, options, &Memory::unlimited()).unwrap();
        let fast = FastRow::new(reader.layout())?;
        let take = |line: &&str| {
            let mut batch = reader.plan.empty_batch(1, 100);
            let text = format!("{line}\n1 2\n       ");
            fast.rows(text.as_bytes(), (1, 100), true, &mut batch) == (1, line.len() + 1)
        };
        Some(rest.iter().map(take).collect())
    }

    /// What the differential tests cannot see: a row that files have most is not left to the
    /// general parser, which would read it as well.
    #[test]
    fn the_rows_that_files_have_most_are_taken() {
        let options = |ids, weight: Option<&str>, time: Option<&str>| TextOptions {
            ids,
            weight: weight.map(str::to_owned),
            time: time.map(str::to_owned),
            ..TextOptions::default()
        };
        let auto = |weight, time| options(IdType::Auto, weight, time);
        for (head, options, rest) in [
            (
                "1 2\n",
                auto(None, None),
                &[
                    "3 4",
                    "3\t4",
                    "  3   4  ",
                    "3 4\r",
                    "4294967296 18446744073709551615",
                ][..],
            ),
            (
                "1,2,x\n",
                auto(None, None),
                &["3,4,", "3, 4, y z", "3,4,\u{e9}\r"],
            ),
            (
                "-1;2\n",
                auto(None, None),
                &["3;-4", "-9223372036854775808;0"],
            ),
            (
                "a\tb\n",
                auto(None, None),
                &["c\td e", "\u{e9} \t 7", "a\"b\t\u{4e2d}"],
            ),
            ("0x1f 2\n", options(IdType::Hex, None, None), &["0Xff ff"]),
            (
                "1 2 0.5 7\n",
                auto(Some("3"), Some("4")),
                &["3 4 -1e3 -8", "3 4 9007199254740992 8"],
            ),
            (
                "1 2 2024-01-02\n",
                auto(None, Some("3")),
                &["3 4 2024-01-02T03:04:05Z"],
            ),
        ] {
            let all = vec![true; rest.len()];
            assert_eq!(taken(head, &options, rest), Some(all), "after {head:?}");
        }
        // And one that has something to be said of it is left.
        for (head, options, rest) in [
            (
                "1 2\n",
                auto(None, None),
                &[
                    "", "3", "3 4 5", "03 4", "3 -4", "3 \"4\"", "3 x", "3 4\r ", "3,4",
                ][..],
            ),
            (
                "1,2,x\n",
                auto(None, None),
                &["3,4", ",4,x", "3,4,\"y\"", "3,4,x,", "3,4 5,x"],
            ),
            ("a\tb\n", auto(None, None), &["\tb", "a\t", "\"a\"\tb", "a"]),
            (
                "1 2 0.5 7\n",
                auto(Some("3"), Some("4")),
                &["3 4 x 1", "3 4 9007199254740993 1", "3 4 1 1.5"],
            ),
            (
                "1 2 2024-01-02\n",
                auto(None, Some("3")),
                &["3 4 2024-01-02T03:04:05.1234567Z"],
            ),
        ] {
            let none = vec![false; rest.len()];
            assert_eq!(taken(head, &options, rest), Some(none), "after {head:?}");
        }
    }
}
