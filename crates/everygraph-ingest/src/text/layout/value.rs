// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What one value of a table is, by its form, and what a column is by its values. Every rule of
//! the layout that asks for a number, a date, a mark or a word asks here.

use super::grid::Cell;
use crate::text::RowNames;
use crate::text::number::Numbers;
use crate::text::parse::{decimal_id, float, signed, unsigned};
use crate::text::time::{Written, written};
use crate::text::time_format::TimeFormat;

/// What a value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// It is empty, or what a program writes for no value.
    None,
    /// Text without a letter and without a digit: `->`, `--`, `:`.
    Mark,
    /// A whole number, also as a program wrote it with a fraction of zeros.
    Integer,
    /// It says how much or when: a number with a fraction, a share, an amount of money, a date or
    /// a time of the day.
    Measure,
    /// A number of letters and digits alone, which may be a name: the hash `12e4567`.
    Code,
    /// Digits and marks, and no number of the forms above: `192.168.0.1`.
    Digits,
    Word,
}

impl Kind {
    pub(super) fn of(value: &[u8]) -> Self {
        let has_digit = value.iter().any(u8::is_ascii_digit);
        if is_none(value) {
            Self::None
        } else if is_mark(value) {
            Self::Mark
        } else if !has_digit {
            // `Infinity` is a number.
            if float(value).is_ok() {
                Self::Measure
            } else {
                Self::Word
            }
        } else if is_integer(value) {
            Self::Integer
        } else if is_date(value) || is_clock(value) {
            Self::Measure
        } else if is_quantity(value) {
            let is_plain = value.iter().all(u8::is_ascii_alphanumeric);
            let has_letter = value.iter().any(u8::is_ascii_alphabetic);
            if is_plain && has_letter {
                Self::Code
            } else {
                Self::Measure
            }
        } else if !value.iter().any(u8::is_ascii_alphabetic) || is_hex(value) {
            Self::Digits
        } else {
            Self::Word
        }
    }

    /// Whether it says how much or when, and may be a name or not.
    pub(super) fn is_measure(self) -> bool {
        matches!(self, Self::Measure | Self::Code)
    }
}

/// Whether a value is a figure and no name: a number, a date, an amount with its mark.
pub(super) fn is_figure(value: &[u8]) -> bool {
    let has_figure = !matches!(Kind::of(value), Kind::None | Kind::Mark | Kind::Word);
    has_figure && value.iter().any(u8::is_ascii_digit)
}

/// Whether a value may be a name: it is no figure and does not stand for none.
pub(super) fn is_word(value: &[u8]) -> bool {
    !is_none(value) && !is_figure(value)
}

/// Whether a value stands for none: it is empty, or what a program writes for that.
pub(super) fn is_none(value: &[u8]) -> bool {
    const NONE: [&str; 12] = [
        "", "-", "?", "na", "n/a", "#n/a", "n.a.", "n.d.", "nan", "null", "none", "\\n",
    ];
    value.len() <= 4 && (NONE.iter()).any(|none| value.eq_ignore_ascii_case(none.as_bytes()))
}

/// Whether `value` is text without a letter, a digit or a picture: `->`, `--`, `:`. A name of
/// emoji alone is a name.
pub(super) fn is_mark(value: &[u8]) -> bool {
    let is_of_marks = |c: char| {
        // Marks of Latin-1, dashes and dots, arrows and signs of mathematics.
        let is_block =
            matches!(c, '\u{a1}'..='\u{bf}' | '\u{2010}'..='\u{2027}' | '\u{2190}'..='\u{22ff}');
        c.is_ascii_punctuation() || c.is_whitespace() || is_block && !c.is_alphanumeric()
    };
    let text = str::from_utf8(value);
    text.is_ok_and(|text| !text.is_empty() && text.chars().all(is_of_marks))
}

/// Whether a value is a whole number, also as a program wrote it with a fraction of zeros.
fn is_integer(value: &[u8]) -> bool {
    decimal_id(value).is_some() || signed(value, true).is_ok() || unsigned(value, true).is_ok()
}

/// Whether the reader of the times takes it for a date.
fn is_date(value: &[u8]) -> bool {
    written(value) == Some(Written::Date) || !TimeFormat::that_read(&[value]).is_empty()
}

/// Whether it is a time of the day: `10:30`, `9:05:12.250`.
fn is_clock(value: &[u8]) -> bool {
    let mut parts = value.split(|&b| b == b':');
    let below = |part: &[u8], most: u8| {
        let number = str::from_utf8(part)
            .ok()
            .and_then(|part| part.parse::<u8>().ok());
        (1..=2).contains(&part.len()) && number.is_some_and(|number| number < most)
    };
    let hours = parts.next().is_some_and(|hours| below(hours, 24));
    let minutes = parts
        .next()
        .is_some_and(|part| part.len() == 2 && below(part, 60));
    let seconds = parts.next().is_none_or(|part| {
        let (whole, fraction) = part.split_at(part.len().min(2));
        let is_fraction = fraction.is_empty()
            || matches!(fraction, [b'.' | b',', digits @ ..]
                if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit));
        whole.len() == 2 && below(whole, 60) && is_fraction
    });
    hours && minutes && seconds && parts.next().is_none()
}

/// Whether it is a number or an amount as the reader of the weights takes them, or a share or a
/// bound of one: `5%`, `<2e-16`.
fn is_quantity(value: &[u8]) -> bool {
    let is_number =
        |value: &[u8]| float(value).is_ok() || Numbers::is_one(value) || Numbers::is_amount(value);
    let is_whole = |value: &[u8]| is_integer(value) || is_number(value);
    let bound = value
        .strip_prefix(b"<")
        .or_else(|| value.strip_prefix(b">"));
    let bound = bound.map(|bound| bound.strip_prefix(b"=").unwrap_or(bound));
    let share = value.strip_suffix(b"%");
    is_number(value) || (bound.into_iter().chain(share)).any(|part| is_whole(part.trim_ascii()))
}

/// Whether it is a hexadecimal number after `0x`.
fn is_hex(value: &[u8]) -> bool {
    let digits = value
        .strip_prefix(b"0x")
        .or_else(|| value.strip_prefix(b"0X"));
    digits.is_some_and(|digits| !digits.is_empty() && digits.iter().all(u8::is_ascii_hexdigit))
}

/// What every value of a column is, but for the empty ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Values {
    /// There is none.
    Empty,
    Integers,
    Texts,
}

/// A column by its first rows.
#[derive(Clone, Copy, Debug)]
pub(super) struct Column<'a> {
    pub(super) values: Values,
    /// Whether its values are 0, 1, 2, or 1, 2, 3, without a gap.
    pub(super) counts: bool,
    /// Whether no two are the same, and none is empty.
    pub(super) is_unique: bool,
    /// Whether each is between quotes.
    pub(super) is_quoted: bool,
    /// The first value that is seldom a node.
    ///
    /// It [says how much or when](Kind::Measure). One is enough, whatever the others are, but for a
    /// [`Kind::Code`]: it counts where every value says how much or when. What stands for no value
    /// is neither. Or it is a mark, and every value is one or stands for none, as the `->` of
    /// `0 -> 1`.
    pub(super) no_node: Option<&'a [u8]>,
}

impl<'a> Column<'a> {
    pub(super) fn of(cells: impl Iterator<Item = Cell<'a>>) -> Self {
        let mut is_quoted = true;
        let cells = cells.inspect(|cell| is_quoted &= cell.is_quoted);
        let mut values: Vec<&[u8]> = cells.map(|cell| cell.value).collect();
        let is_there = |value: &&&[u8]| !value.is_empty();
        let all = match values.iter().find(is_there) {
            None => Values::Empty,
            Some(_)
                if values
                    .iter()
                    .filter(is_there)
                    .all(|value| is_integer(value)) =>
            {
                Values::Integers
            }
            Some(_) => Values::Texts,
        };
        let no_node = match all {
            Values::Texts => no_node(&values),
            _ => None,
        };
        let counts = counts(&values);
        values.sort_unstable();
        Self {
            values: all,
            counts,
            is_unique: values.first().is_some_and(|first| !first.is_empty())
                && values.windows(2).all(|two| two[0] != two[1]),
            is_quoted,
            no_node,
        }
    }

    /// Whether no first row has a value in it.
    pub(super) fn is_empty(&self) -> bool {
        self.values == Values::Empty
    }

    /// How it names the rows, where it does.
    pub(super) fn row_names(&self) -> RowNames {
        if self.counts {
            RowNames::Numbers
        } else {
            RowNames::Words
        }
    }
}

/// Whether the values are 0, 1, 2, or 1, 2, 3, without a gap.
fn counts(values: &[&[u8]]) -> bool {
    let number = |value: &[u8]| str::from_utf8(value).ok()?.parse::<u64>().ok();
    let first = values.first().and_then(|value| number(value));
    first.is_some_and(|first| {
        first < 2
            && (first..)
                .zip(values)
                .all(|(is, value)| number(value) == Some(is))
    })
}

/// [`Column::no_node`].
fn no_node<'a>(values: &[&'a [u8]]) -> Option<&'a [u8]> {
    let there = || values.iter().copied().filter(|value| !value.is_empty());
    if there().any(is_mark) && there().all(|value| is_mark(value) || is_none(value)) {
        return there().next();
    }
    let kinds = || there().map(|value| (value, Kind::of(value)));
    let first = |of: fn(Kind) -> bool| kinds().find(|&(_, kind)| of(kind)).map(|(value, _)| value);
    let are_all =
        || kinds().all(|(_, kind)| kind.is_measure() || matches!(kind, Kind::Integer | Kind::None));
    first(|kind| kind == Kind::Measure).or_else(|| first(Kind::is_measure).filter(|_| are_all()))
}
