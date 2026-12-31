// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What stands for no value in a text: `NA`, `null`, `-`.
//!
//! At an end of an edge such a word is a node or a missing value, and only the other values of the
//! column tell. `NA` among the codes `ZA`, `BW` and `ZM` is Namibia; among numbers or long names it
//! is what R writes for a value that is missing. So it is a node where the column has [`Codes`] of
//! its form, or where the caller asks for text, and else its row is not valid
//! ([`ProblemKind::NoValue`](super::ProblemKind::NoValue)), wherever in the text it is.

use super::layout::Cell;
use super::parse::Field;

/// The longest of them.
const LONGEST: usize = 4;

/// Whether a value stands for none: it is empty, or what a program or a person writes for that.
/// `Na` is sodium, and `Nan` a name.
#[inline]
pub(crate) fn is_none(value: &[u8]) -> bool {
    const WORDS: [&str; 7] = ["na", "n/a", "n.a.", "n.d.", "nan", "null", "none"];
    const AS_WRITTEN: [&str; 7] = ["-", "?", "\\N", "#N/A", "NaN", "Null", "None"];
    let may_be = matches!(value, [] | [b'n' | b'N' | b'-' | b'?' | b'\\' | b'#', ..]);
    if !may_be || value.len() > LONGEST {
        return false;
    }
    let of_one_case =
        !(value.iter().any(u8::is_ascii_lowercase) && value.iter().any(u8::is_ascii_uppercase));
    value.is_empty()
        || AS_WRITTEN.iter().any(|word| value == word.as_bytes())
        || of_one_case && (WORDS.iter()).any(|word| value.eq_ignore_ascii_case(word.as_bytes()))
}

/// The values that the caller gives for a cell that has none, as `NA` and `-`: each once, and in one
/// order whatever the one that they are given in, so that the same values are the same table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Missing(Vec<String>);

impl<T: Into<String>> FromIterator<T> for Missing {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        let mut values: Vec<String> = values.into_iter().map(Into::into).collect();
        values.sort_unstable();
        values.dedup();
        Self(values)
    }
}

impl Missing {
    /// The most bytes of all the values together. The record of a graph has 64 KiB, and keeps each
    /// value twice and its count: there is room for the most values that these bytes can be.
    pub const MOST_BYTES: usize = 1024;

    /// Whether a graph can keep them: a build would else fail at its end.
    #[must_use]
    pub fn fits(&self) -> bool {
        self.0.iter().map(String::len).sum::<usize>() <= Self::MOST_BYTES
    }

    /// The values: a place in what follows is one of them.
    #[must_use]
    pub fn values(&self) -> &[String] {
        &self.0
    }

    /// Whether there is none: then only an empty cell has no value.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The place of the value that is `text`.
    pub(crate) fn place(&self, text: &str) -> Option<usize> {
        self.0.iter().position(|value| value == text)
    }

    /// The place of the value that `field` of `line` has.
    #[inline]
    pub(super) fn place_of(&self, field: Field, line: &[u8]) -> Option<usize> {
        self.0.iter().position(|v| field.is(v.as_bytes(), line))
    }

    /// What a table remembers of them.
    pub(crate) fn form(&self) -> Option<String> {
        (!self.is_empty()).then(|| format!("missing {:?}", self.0))
    }

    /// Each with none of its cells counted.
    pub(crate) fn uncounted(&self) -> Vec<(String, u64)> {
        self.0.iter().map(|value| (value.clone(), 0)).collect()
    }
}

/// Adds the cells of a part to `all`, of each value ([`Missing::uncounted`]); a part that met none
/// has no list.
pub(crate) fn add_cells(all: &mut [(String, u64)], part: &[u64]) {
    for ((_, all), cells) in all.iter_mut().zip(part) {
        *all += cells;
    }
}

/// The first value for none that was read as a node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Word([u8; LONGEST]);

impl Word {
    /// `value`, one that [`is_none`] and is made of letters.
    pub(crate) fn of(value: &[u8]) -> Self {
        let mut word = [0; LONGEST];
        for (at, &byte) in word.iter_mut().zip(value) {
            *at = byte;
        }
        Self(word)
    }

    /// Its letters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        let len = self.0.iter().take_while(|&&b| b != 0).count();
        str::from_utf8(&self.0[..len]).unwrap_or_default()
    }
}

/// The one narrow form of every value of a column: codes, as those of countries, of currencies and
/// of shares are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Codes {
    /// Whether their letters are capitals.
    are_capitals: bool,
    /// Their letters, where each has as many and up to [`Self::MOST_FIXED`]: those of countries
    /// have two, or three.
    letters: Option<usize>,
    /// Whether each is between quotes: R writes `NA` without them for a value that is missing.
    are_quoted: bool,
}

impl Codes {
    /// The most letters of a code.
    const MOST: usize = 5;
    /// The most where all have as many. Of small letters, longer ones are words.
    const MOST_FIXED: usize = 3;

    /// Those of the column with these `cells`; `None` where a value is none.
    pub(super) fn of<'a>(cells: impl Iterator<Item = Cell<'a>>) -> Option<Self> {
        let mut cells = cells.filter(|cell| !is_none(cell.value));
        let first = cells.next()?;
        let mut codes = Self {
            are_capitals: first.value.first()?.is_ascii_uppercase(),
            letters: Some(first.value.len()).filter(|&n| n <= Self::MOST_FIXED),
            are_quoted: first.is_quoted,
        };
        for cell in std::iter::once(first).chain(cells) {
            if cell.value.len() > Self::MOST || !codes.are_of_its_case(cell.value) {
                return None;
            }
            codes.letters = codes.letters.filter(|&letters| letters == cell.value.len());
            codes.are_quoted &= cell.is_quoted;
        }
        (codes.are_capitals || codes.letters.is_some()).then_some(codes)
    }

    fn are_of_its_case(self, value: &[u8]) -> bool {
        value.iter().all(match self.are_capitals {
            true => u8::is_ascii_uppercase,
            false => u8::is_ascii_lowercase,
        })
    }

    /// Whether `cell` has their form.
    pub(super) fn has(self, cell: Cell<'_>) -> bool {
        self.are_of_its_case(cell.value)
            && self.letters.is_none_or(|n| n == cell.value.len())
            && (cell.is_quoted || !self.are_quoted)
    }
}
