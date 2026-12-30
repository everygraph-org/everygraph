// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What stands for no value in a text: `NA`, `null`, `-`.
//!
//! At an end of an edge such a word is a node or a missing value, and only the other values of the
//! column tell. `NA` among the codes `ZA`, `BW` and `ZM` is Namibia; among numbers or long names it
//! is what R writes for a value that is missing. So it is a node where the column has [`Codes`] of
//! its form, or where the caller asks for text, and else its row is not valid
//! ([`ProblemKind::NoValue`](super::ProblemKind::NoValue)), wherever in the text it is.

use super::layout::Cell;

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
