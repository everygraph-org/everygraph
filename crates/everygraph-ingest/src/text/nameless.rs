// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the column of a table is that its first line leaves without a name.
//!
//! Programs write the names of the columns, and leave out that of the first when it names the rows;
//! a mark may end each row and not the names; a person leaves a cell of the header blank, or writes
//! a title. The same bytes may be of two of these, which are then two graphs. So every answer that
//! may be true is a candidate, [`of_short`] and [`of_blank`] take the signs of all of them
//! together, and a table is read only when one is left. The table of the signs is in
//! `docs/spec/graph-semantics.md` § 2.3.

use super::detect::Line;
use super::number::Numbers;
use super::parse::{decimal_id, each_field, is_blank, signed, unsigned};
use super::time::{Written, written};

/// What the column without a name is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nameless {
    /// The first: it names the rows, by their numbers or by words, and is no end of an edge.
    Rows,
    /// The last: a mark ends each row, or its name is missing.
    Last,
    /// None, since the first line is a title and no header.
    Title,
    /// The last, or none: the graph is the same.
    LastOrTitle,
    /// This one is an end of an edge, whose cell of the header is blank.
    End(usize),
}

/// A table by one of the answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The answer.
    pub nameless: Nameless,
    /// Position of the source column.
    pub source: usize,
    /// Position of the target column.
    pub target: usize,
    /// Position of the weight column.
    pub weight: Option<usize>,
    /// Position of the time column.
    pub time: Option<usize>,
    /// What the names of the ends, or a comment, say of the direction.
    pub directed: Option<bool>,
}

/// What every value of a column is, but for the empty ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// There is none.
    Empty,
    Integers,
    /// Numbers, some with a fraction, or dates: no end of an edge.
    Measures,
    Texts,
}

/// A column of the first rows.
struct Column {
    kind: Kind,
    /// Whether its values are 0, 1, 2, or 1, 2, 3, without a gap.
    counts: bool,
    /// Whether they are integers, each above the one before.
    grows: bool,
    /// Whether no two are the same, and none is empty.
    is_unique: bool,
    /// Whether each is between quotes.
    is_quoted: bool,
}

/// The first line of a text and its first rows.
#[derive(Clone, Copy)]
pub(super) struct Head<'a> {
    pub(super) line: &'a [u8],
    pub(super) rows: &'a [Line<'a>],
    pub(super) delimiter: Option<u8>,
}

impl Head<'_> {
    fn column(self, at: usize) -> Column {
        let mut values: Vec<&[u8]> = Vec::with_capacity(self.rows.len());
        let mut is_quoted = true;
        for Line { text: row, .. } in self.rows {
            let mut found = 0;
            let _ = each_field(row, self.delimiter, |field| {
                if found == at {
                    values.push(field.value(row));
                    is_quoted &= field.is_cell(row);
                }
                found += 1;
            });
        }
        let number = |value: &[u8]| std::str::from_utf8(value).ok()?.parse::<u64>().ok();
        let first = values.first().and_then(|value| number(value));
        let numbers = values.iter().map(|value| number(value));
        let counts = first.is_some_and(|first| {
            first < 2 && (first..).zip(numbers.clone()).all(|(is, n)| n == Some(is))
        });
        let grows = first.is_some()
            && numbers
                .clone()
                .zip(numbers.skip(1))
                .all(|(a, b)| b.is_some() && a < b);
        let kind = Kind::of(&values);
        values.sort_unstable();
        Column {
            kind,
            counts,
            grows,
            is_unique: values.first().is_some_and(|first| !first.is_empty())
                && values.windows(2).all(|two| two[0] != two[1]),
            is_quoted,
        }
    }

    /// Which of the first `columns` columns have no value in any row.
    pub(super) fn empty_columns(self, columns: usize) -> Vec<bool> {
        let mut is_empty = vec![true; columns];
        for Line { text: row, .. } in self.rows {
            let mut at = 0;
            let _ = each_field(row, self.delimiter, |field| {
                if let Some(is_empty) = is_empty.get_mut(at) {
                    *is_empty &= field.value(row).is_empty();
                }
                at += 1;
            });
        }
        is_empty
    }

    /// Whether every field of the first line is between quotes.
    fn has_quoted_names(self) -> bool {
        let mut is_quoted = true;
        let read = each_field(self.line, self.delimiter, |field| {
            is_quoted &= field.is_cell(self.line);
        });
        read.is_ok() && is_quoted
    }

    /// Whether the columns are aligned at their ends, as `to_string()` of pandas and `print()` of R
    /// write them: every line is as long as the first, which has blanks where the rows have their
    /// names.
    fn is_aligned(self) -> bool {
        let letters = |line: &[u8]| line.iter().filter(|&&b| b & 0xC0 != 0x80).count();
        let all = letters(self.line);
        self.delimiter.is_none()
            && self.line.first().is_some_and(|&b| is_blank(b))
            && self.rows.iter().all(|row| letters(row.text) == all)
    }

    /// Whether each row ends with a mark that no value is after, not even `""`.
    pub(super) fn ends_with_marks(self) -> bool {
        let is_mark = |&Line { text: row, .. }: &Line<'_>| {
            let mut last = false;
            let read = each_field(row, self.delimiter, |field| {
                last = field.value(row).is_empty() && !field.is_cell(row);
            });
            read.is_ok() && last
        };
        self.delimiter.is_some() && self.rows.iter().all(is_mark)
    }

    /// What two columns are as the ends of an edge.
    fn ends(self, [source, target]: [usize; 2]) -> Ends {
        let kinds = [source, target].map(|at| self.column(at).kind);
        Ends {
            are_alike: matches!(
                kinds,
                [Kind::Integers, Kind::Integers] | [Kind::Texts, Kind::Texts]
            ),
            are_measures: kinds.contains(&Kind::Measures),
            are_empty: kinds.contains(&Kind::Empty),
        }
    }
}

/// Two columns, as the ends of an edge.
#[derive(Clone, Copy)]
struct Ends {
    /// Whether both have integers, or both have texts.
    are_alike: bool,
    /// Whether one of them has numbers with a fraction, or dates.
    are_measures: bool,
    /// Whether one of them has no value.
    are_empty: bool,
}

impl Kind {
    fn of(values: &[&[u8]]) -> Self {
        let integer = |v: &[u8]| {
            decimal_id(v).is_some() || signed(v, true).is_ok() || unsigned(v, true).is_ok()
        };
        let measure = |v: &[u8]| {
            Numbers::is_one(v) || matches!(written(v), Some(Written::Date | Written::Fraction))
        };
        let mut kind = Self::Empty;
        for value in values.iter().filter(|value| !value.is_empty()) {
            kind = match kind {
                Self::Empty | Self::Integers if integer(value) => Self::Integers,
                Self::Empty | Self::Integers | Self::Measures
                    if integer(value) || measure(value) =>
                {
                    Self::Measures
                }
                _ => return Self::Texts,
            };
        }
        kind
    }
}

/// The answers that may be true of a first line with one name fewer than each row has fields.
/// `ends` are the two ends when the first column has no name, and when the last has none or the
/// line is a title; `None` where the columns asked for are not there. `is_header` where its words, or
/// the caller, say that it is no title. One answer alone is true, unless it is the last column and
/// this has values: a weight would be left out with nothing said.
///
/// - `Rows`: the first fields may name the rows. They count from 0 or 1, no two are the same, or a
///   program wrote the names: each is in quotes, and so is each first field, or the columns are
///   aligned. No end is then a measure. None is without a value either, but where they count.
/// - `Last`: no program wrote the names, but where each row ends with a mark. Where the rows count,
///   and the ends after their numbers are alike, a name that is missing is not looked for.
/// - `Title`: no program wrote the names, no word is a name, and no mark ends each row, which would
///   be the same graph as `Last`. Where the rows count, and the ends after their numbers are alike,
///   those of a title are too: `who whom` over `1 anna bruno` is no title.
pub(super) fn of_short(
    head: Head<'_>,
    is_header: bool,
    [after, before]: [Option<[usize; 2]>; 2],
) -> (Vec<Nameless>, bool) {
    let first = head.column(0);
    let is_marked = head.ends_with_marks();
    let of_program = head.has_quoted_names() && first.is_quoted || head.is_aligned();
    let counts = first.counts && head.rows.len() > 1;
    let after = after.map(|ends| head.ends(ends));
    let before = before.map(|ends| head.ends(ends));
    let numbers_edges = counts && after.is_some_and(|ends| ends.are_alike);
    // Row numbers that start again, as those of two tables that were put together.
    let are_repeated = first.kind == Kind::Integers
        && after.is_some_and(|ends| ends.are_alike)
        && before.is_none_or(|ends| !ends.are_alike);
    let rows = after.is_some_and(|ends| {
        (counts || first.is_unique || of_program || are_repeated)
            && !ends.are_measures
            && (counts || !ends.are_empty)
    });
    let last = before.is_some() && (is_marked || !of_program && !numbers_edges);
    let title = before.is_some_and(|ends| {
        !of_program && !is_marked && !is_header && !(numbers_edges && !ends.are_alike)
    });
    let of_last = match (last, title) {
        (true, true) => Some(Nameless::LastOrTitle),
        (true, false) => Some(Nameless::Last),
        (false, true) => Some(Nameless::Title),
        (false, false) => None,
    };
    let left: Vec<_> = (rows.then_some(Nameless::Rows).into_iter())
        .chain(of_last)
        .collect();
    let is_read = left == [Nameless::Rows] || left == [Nameless::Last] && is_marked;
    (left, is_read)
}

/// The answers that may be true of a column whose cell of the header is blank.
#[derive(Clone, Copy)]
pub(super) struct Blank {
    /// It names the rows.
    pub(super) rows: bool,
    /// It is an end of an edge.
    pub(super) end: bool,
}

/// What the column `at` may be, whose name in a whole header [names
/// nothing](super::options::has_no_name): one that pandas gave it where it `is_called`, else an empty
/// one. `ends` are the two ends when it names the rows, `None` where no two columns are left for
/// them, and when it is one of them. Neither answer is true where an end by it is a measure, or has
/// no value.
///
/// - `rows`: it has integers, or an empty name. What pandas calls `Unnamed: 0`, and has texts, is a
///   blank cell of a sheet over nodes.
/// - `end`: it does not count from 0 or 1; R did not write it, with its empty name and each of its
///   values in quotes; and it is not of integers that grow, `3 7 9`, the numbers of rows that were
///   chosen, which are unlike the column after them where the ends after them are alike.
pub(super) fn of_blank(
    head: Head<'_>,
    at: usize,
    is_called: bool,
    [after, with]: [Option<[usize; 2]>; 2],
) -> Blank {
    let column = head.column(at);
    let [after, with] = [after, with].map(|ends| ends.map(|ends| head.ends(ends)));
    let can = |ends: Option<Ends>| ends.is_some_and(|e| !e.are_measures && !e.are_empty);
    let are_alike = |ends: Option<Ends>| ends.is_some_and(|ends| ends.are_alike);
    let of_program = column.is_quoted && !is_called && head.has_quoted_names();
    let numbers_rows = column.counts || column.grows && are_alike(after) && !are_alike(with);
    Blank {
        rows: can(after) && (!is_called || column.kind == Kind::Integers),
        end: can(with) && !of_program && !numbers_rows,
    }
}
