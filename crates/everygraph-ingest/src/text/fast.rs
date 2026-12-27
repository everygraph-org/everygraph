// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rows that files have most, read 8 bytes at a time.
//!
//! [`FastRow`] reads a row in one pass over its bytes, with no search for the end of its line
//! first. It takes a row only where the general parser (module `parse`) gives the same values
//! and has nothing to say of them, and it refuses every other: a field that starts with a
//! quote, an identifier that starts with a zero, a weight that a float does not hold, a wrong
//! number of fields, and any value that is not valid. The general parser then reads that line,
//! so what a row of text means, and what is said of it, is written there alone.

use std::ops::Range;

use super::parse::{float, hex, is_blank, rounds, signed_of};
use super::{Batch, Delimiter, IdType, Ids, Layout, Strings, Times, time};

/// A byte in each of the 8 places of a word.
const fn all(byte: u8) -> u64 {
    u64::from_ne_bytes([byte; 8])
}

/// The high bit of each byte.
const HIGH: u64 = all(0x80);

/// The 8 bytes of `text` from `at`, the first in the lowest place.
fn word(text: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*text.get(at..)?.first_chunk()?))
}

/// The place of the lowest marked byte of `marks`, whose bytes are 0 or have their high bit
/// set; 8 when there is none.
fn first(marks: u64) -> usize {
    (marks.trailing_zeros() / 8) as usize
}

/// Where the first of `bytes` is in `text`.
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
fn digits(word: u64) -> usize {
    // A digit is 0 to 9 here, and 0x76 and more stays below 0x80; a carry out of a byte that
    // is no digit reaches only those after it.
    let x = word ^ all(b'0');
    first((x.wrapping_add(all(0x76)) | x) & HIGH)
}

/// The value of the `n` digits, 1 to 8, at the start of `word`: pairs of digits, then pairs of
/// those, then the two halves.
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
fn integer(text: &[u8], at: usize) -> Option<(u64, usize)> {
    let start = word(text, at)?;
    let mut n = digits(start);
    if n == 0 || (n > 1 && text[at] == b'0') {
        return None;
    }
    let mut whole = value(start, n);
    let mut end = at + n;
    while n == 8 {
        let next = word(text, end)?;
        n = digits(next);
        if n == 0 {
            break;
        }
        whole = whole.checked_mul(POWERS[n])?.checked_add(value(next, n))?;
        end += n;
    }
    Some((whole, end))
}

/// As [`integer`], one that fits in an `i64`, after a `-` when it is negative.
fn signed(text: &[u8], at: usize) -> Option<(i64, usize)> {
    let negative = text.get(at) == Some(&b'-');
    let (magnitude, end) = integer(text, at + usize::from(negative))?;
    Some((signed_of(negative, magnitude)?, end))
}

/// What a column that is read becomes.
#[derive(Clone, Copy, Debug)]
enum Role {
    Source,
    Target,
    Weight,
    Time,
    Kind,
    /// This one of [`Batch::extra`].
    Extra(usize),
}

/// What follows a field.
enum Next {
    /// The field that starts here, or the blanks before it.
    Field(usize),
    /// The line that starts here.
    Line(usize),
}

/// The rows of a [`Layout`] that are read 8 bytes at a time.
#[derive(Debug)]
pub(super) struct FastRow {
    /// The byte between fields; runs of blanks when `None`.
    delimiter: Option<u8>,
    /// What ends a field: the bytes between fields, and the end of the line.
    ends: [u8; 3],
    /// The fields of a row.
    fields: usize,
    ids: IdType,
    times: Times,
    /// The columns read, in their order.
    read: Vec<(usize, Role)>,
}

impl FastRow {
    /// The rows of `layout`; `None` where the general parser reads every row: a column has two
    /// roles, the two kinds of node are told apart, or the delimiter may be in a number.
    pub(super) fn new(layout: &Layout) -> Option<Self> {
        let (delimiter, ends) = match layout.delimiter {
            Delimiter::Byte(d) if d.is_ascii_alphanumeric() || b"-\"\r\n".contains(&d) => {
                return None;
            }
            Delimiter::Byte(d) => (Some(d), [d, b'\n', b'\n']),
            Delimiter::Auto | Delimiter::Whitespace => (None, [b' ', b'\t', b'\n']),
        };
        let mut read = vec![(layout.source, Role::Source), (layout.target, Role::Target)];
        read.extend(layout.weight.map(|c| (c, Role::Weight)));
        read.extend(layout.time.map(|c| (c, Role::Time)));
        read.extend(layout.kind.map(|c| (c, Role::Kind)));
        let extra = layout.extra.iter().enumerate();
        read.extend(extra.map(|(k, &c)| (c, Role::Extra(k))));
        read.sort_by_key(|&(column, _)| column);
        let one_role = read.windows(2).all(|pair| pair[0].0 < pair[1].0);
        (one_role && layout.digits.is_none()).then_some(Self {
            delimiter,
            ends,
            fields: layout.columns,
            ids: layout.ids,
            times: layout.times.unwrap_or(Times::Numbers),
            read,
        })
    }

    /// Appends the row of the line at `at` to `batch`, where no column grows, and returns where
    /// the next line starts. `None` when the general parser is to read the line: a part of the
    /// row may then be in `batch`.
    pub(super) fn row(&self, text: &[u8], mut at: usize, batch: &mut Batch) -> Option<usize> {
        let mut read = self.read.iter();
        let mut role = read.next();
        for column in 0..self.fields {
            while is_blank(*text.get(at)?) && Some(text[at]) != self.delimiter {
                at += 1;
            }
            let end = match role {
                Some(&(c, r)) if c == column => {
                    role = read.next();
                    self.column(r, text, at, batch)?
                }
                _ => self.field(text, at)?.end,
            };
            match self.after(text, end)? {
                Next::Field(next) if column + 1 < self.fields => at = next,
                Next::Line(next) if column + 1 == self.fields => return Some(next),
                _ => return None,
            }
        }
        None
    }

    /// Appends the field at `at` to the column of `role`, and returns where it ends.
    fn column(&self, role: Role, text: &[u8], at: usize, batch: &mut Batch) -> Option<usize> {
        let strings = match role {
            Role::Source => return self.id(text, at, &mut batch.source),
            Role::Target => return self.id(text, at, &mut batch.target),
            Role::Weight => {
                let field = self.field(text, at)?;
                let digits = &text[field.clone()];
                let weight = float(digits).ok().filter(|&w| !rounds(digits, w))?;
                batch.weight.as_mut()?.push(weight);
                return Some(field.end);
            }
            Role::Time => {
                let (time, end) = match self.times {
                    Times::Numbers => signed(text, at)?,
                    times => {
                        let field = self.field(text, at)?;
                        let written = &text[field.clone()];
                        let time = time::parse(written, times).ok()?;
                        if time::is_truncated(written, times) {
                            return None;
                        }
                        (time, field.end)
                    }
                };
                batch.time.as_mut()?.push(time);
                return Some(end);
            }
            Role::Kind => batch.kind.as_mut()?,
            Role::Extra(k) => &mut batch.extra[k],
        };
        let field = self.field(text, at)?;
        push(strings, &text[field.clone()])?;
        Some(field.end)
    }

    /// Appends the identifier at `at` to `ids`, and returns where it ends.
    fn id(&self, text: &[u8], at: usize, ids: &mut Ids) -> Option<usize> {
        match ids {
            Ids::Integer(ids) if self.ids == IdType::Hex => {
                let field = self.field(text, at)?;
                ids.push(hex(&text[field.clone()]).ok()?);
                Some(field.end)
            }
            Ids::Integer(ids) => {
                let (id, end) = integer(text, at)?;
                ids.push(id);
                Some(end)
            }
            Ids::Signed(ids) => {
                let (id, end) = signed(text, at)?;
                ids.push(id);
                Some(end)
            }
            Ids::String(ids) => {
                let field = self.field(text, at)?;
                let id = std::str::from_utf8(&text[field.clone()]).ok()?;
                if id.is_empty() {
                    return None;
                }
                push(ids, id.as_bytes())?;
                Some(field.end)
            }
        }
    }

    /// The field at `at`, without the blanks after it, when no quote starts it.
    fn field(&self, text: &[u8], at: usize) -> Option<Range<usize>> {
        let rest = &text[at..];
        if rest.first() == Some(&b'"') {
            return None;
        }
        let mut field = &rest[..find_any(self.ends, rest)?];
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

    /// What follows the field that ends at `at`: the next one, after the byte or the blanks
    /// between them, or the next line. `None` for anything else.
    fn after(&self, text: &[u8], mut at: usize) -> Option<Next> {
        let end = at;
        loop {
            match *text.get(at)? {
                b if Some(b) == self.delimiter => return Some(Next::Field(at + 1)),
                b'\n' => return Some(Next::Line(at + 1)),
                b'\r' if text.get(at + 1) == Some(&b'\n') => return Some(Next::Line(at + 2)),
                b if is_blank(b) => at += 1,
                _ if self.delimiter.is_none() && at > end => return Some(Next::Field(at)),
                _ => return None,
            }
        }
    }
}

/// Appends `value` to `strings` when it has room.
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
            let wanted = [b'\t', b'\n', b' '];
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
            fast.row(text.as_bytes(), 0, &mut batch) == Some(line.len() + 1)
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
