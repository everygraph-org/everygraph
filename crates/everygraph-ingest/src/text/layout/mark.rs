// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The mark that separates the columns of a text, by its first records.
//!
//! It is the only mark that can separate them ([`Signs::can`]), else blanks. A malformed row
//! changes neither: it is reported. Between two marks, or a mark and blanks, the text must show
//! which one it is, or a wrong graph would come out with nothing said. A sign is enough when it
//! holds for one mark alone; those of [`Strength::Weak`] count where no mark has one of the others.

use super::grid::{Cell, Grid, Row};
use crate::text::number::Numbers;
use crate::text::parse::{Within, decimal_id, is_blank, is_digits};
use crate::text::{Delimiter, find};

/// The marks that a text is looked at for, in order; blanks are the last.
pub(in crate::text) const MARKS: [Option<u8>; 5] =
    [Some(b'\t'), Some(b','), Some(b';'), Some(b'|'), None];

/// The marks that a text may have when `asked` is asked for.
pub(super) fn those_of(asked: Delimiter) -> Vec<Option<u8>> {
    match asked {
        Delimiter::Auto => MARKS.to_vec(),
        Delimiter::Whitespace => vec![None],
        Delimiter::Byte(mark) => vec![Some(mark)],
    }
}

/// The mark as a caller asks for it.
pub(super) fn named(mark: Option<u8>) -> Delimiter {
    mark.map_or(Delimiter::Whitespace, Delimiter::Byte)
}

/// What the columns that are asked for say of the mark.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asked {
    /// The two ends, where there is no header.
    pub(super) ends: [usize; 2],
    /// The last position, from 1; 0 without one.
    pub(super) last: usize,
}

/// Why no mark is taken.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NoMark {
    /// These can be it, and no sign tells one of them from the others.
    Several(Vec<Option<u8>>),
    /// What could separate them is in brackets, as in `(1, 2)`; or it is in brackets and
    /// outside them too, as in `Acme "Foo, Bar" Inc,Beta`.
    InBrackets {
        /// The record that shows it.
        at: usize,
        /// Whether blanks can separate them: `anna bruno (a, b), x`.
        or_blanks: bool,
    },
}

/// What the first records of a text are by one mark.
#[derive(Debug)]
pub(super) struct Signs {
    /// The mark; blanks when `None`.
    mark: Option<u8>,
    /// Whether it can separate the columns: more than half of the records have two or more, and
    /// none of the first two ends [inside a bracket](cuts_a_bracket).
    can: bool,
    /// Where it could but for the brackets, the first record that shows it, and whether more than
    /// half of the records have one [outside them](is_outside) too.
    in_brackets: Option<(usize, bool)>,
    /// Whether it is a tab after another mark in every record.
    after_mark: AfterMark,
    /// The columns of the first record; 0 for a malformed one.
    first: usize,
    /// Whether it makes a table: more than half of the records have as many columns as the
    /// first that is not malformed, two or more.
    is_table: bool,
    /// Whether every record has as many as the first, or one more: it may leave out a name.
    is_whole: bool,
    /// The columns of the second record, two or more, where more than half of those after the
    /// first have as many.
    under_first: Option<usize>,
    /// Whether every comma is in a number by it, and none in an end of an edge
    /// ([`has_commas_in_numbers`]).
    has_commas_in_numbers: bool,
    /// Whether the first record names both ends.
    names_ends: bool,
    /// Whether each record has an integer at both ends, and another field.
    has_integer_ends: bool,
    /// Whether one has no more than digits before its first comma: `333 123 4567,347 765 4321`.
    has_groups: bool,
}

/// How much a sign says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strength {
    Strong,
    Weak,
}

impl Signs {
    /// Those of `grid`, whose first record `names_ends` or not.
    pub(super) fn of(grid: &Grid<'_>, names_ends: bool, asked: Asked) -> Self {
        let mark = grid.mark;
        let counts: Vec<Option<usize>> = grid.rows().map(|row| row.fields).collect();
        let is_most = |records: usize| 2 * records > counts.len();
        let has_most = |counts: &[Option<usize>], columns: usize| {
            let same = counts.iter().filter(|&&count| count == Some(columns));
            columns > 1 && 2 * same.count() > counts.len()
        };
        let separated = |row: &Row<'_, '_>| row.fields.is_some_and(|fields| fields > 1);
        let cut: Vec<bool> = (grid.rows())
            .map(|row| separated(&row) && cuts_a_bracket(&row))
            .collect();
        let of_two = grid.rows().filter(separated).count();
        let can = is_most(of_two - cut.iter().filter(|&&cut| cut).count());
        let outside = || {
            let has =
                |row: &Row<'_, '_>| mark.is_some_and(|mark| is_outside(row.record.text, mark));
            is_most(grid.rows().filter(has).count())
        };
        let in_brackets = cut.iter().position(|&cut| cut);
        let first = counts.iter().flatten().next().copied().unwrap_or(0);
        let under_first = counts.get(1).copied().flatten();
        let all_rows =
            |of: fn(&Row<'_, '_>, [usize; 2]) -> bool| grid.rows().all(|row| of(&row, asked.ends));
        Self {
            mark,
            can,
            in_brackets: in_brackets
                .filter(|_| is_most(of_two) && !can)
                .map(|at| (at, outside())),
            after_mark: match mark {
                Some(b'\t') => AfterMark::of(grid),
                _ => AfterMark::No,
            },
            first: counts.first().copied().flatten().unwrap_or(0),
            is_table: has_most(&counts, first),
            is_whole: match counts.split_first() {
                Some((&Some(first), rows)) if first > 1 => {
                    let have = |columns| rows.iter().all(|&count| count == Some(columns));
                    have(first) || have(first + 1)
                }
                _ => false,
            },
            under_first: under_first.filter(|&columns| has_most(&counts[1..], columns)),
            has_commas_in_numbers: mark != Some(b',') && all_rows(has_commas_in_numbers),
            names_ends,
            has_integer_ends: mark.is_none() && all_rows(has_integer_ends),
            has_groups: mark.is_none()
                && grid.rows().any(|row| has_groups_of_digits(row.record.text)),
        }
    }

    /// The most columns of the first two records.
    fn columns(&self) -> usize {
        self.first.max(self.under_first.unwrap_or_default())
    }

    /// Whether it is a mark that can separate the columns. A tab [after each](AfterMark::Each) other
    /// mark is a blank of it.
    fn is_choice(&self) -> bool {
        self.mark.is_some() && self.can
    }

    /// How much this mark's own signs say, among `all` the marks of the text and its blanks:
    ///
    /// 1. strong: the first record names both ends by it: `from,to,note`;
    /// 2. strong: it is a tab, and every record has as many columns, or the first one fewer: text
    ///    has few tabs. Not where another mark is right before the first of each: `Verdi,
    ///    Inc.,<tab>Bianchi`;
    /// 3. strong: it is blanks, beside the comma only, and each record has integer ends: `1 2 a,b`.
    ///    Weak where one has no more than digits before its first comma, which may be a phone
    ///    number;
    /// 4. strong: every comma is in a number or an amount by it, and in no end of an edge, but for
    ///    those between quotes: `anna;bruno;1,50`. It is no comma. Weak for blanks: `anna bruno
    ///    1,50`, but `Via Roma 12,45` is the same;
    /// 5. weak: it is the only mark of the first record, and makes a table. Where the first record
    ///    has two columns, or another number than the second, no other mark may give the records
    ///    under it one number of columns: it is then a title, `Payments, December 2026`.
    ///
    /// One name of a pair, or `weight`, is no sign: `Date, Time` may be the name of one column.
    fn strength(&self, all: &[Self]) -> Option<Strength> {
        let has_commas = all
            .iter()
            .any(|read| read.is_choice() && read.mark == Some(b','));
        let has_numbers = has_commas && self.has_commas_in_numbers;
        let is_strong = self.names_ends
            || match self.mark {
                None => has_only_commas(all) && self.has_integer_ends && !self.has_groups,
                Some(b'\t') if self.is_whole && self.after_mark == AfterMark::No => true,
                Some(_) => has_numbers,
            };
        let is_weak = match self.mark {
            None => has_numbers || self.has_integer_ends,
            Some(_) => self.is_alone_in_first(all),
        };
        match (is_strong, is_weak) {
            (true, _) => Some(Strength::Strong),
            (false, true) => Some(Strength::Weak),
            (false, false) => None,
        }
    }

    /// The fifth sign of [`strength`](Self::strength).
    fn is_alone_in_first(&self, all: &[Self]) -> bool {
        let marks = || all.iter().filter(|read| read.mark.is_some());
        let is_like_second = self.under_first == Some(self.first);
        let is_title = (self.first == 2 || !is_like_second)
            && marks().any(|other| other.mark != self.mark && other.under_first.is_some());
        let is_only = marks().filter(|read| read.first > 1).count() == 1;
        is_only && self.first > 1 && self.is_table && !is_title
    }
}

/// Whether the comma is the only mark that can separate the columns, or none is.
fn has_only_commas(all: &[Signs]) -> bool {
    let mut marks = all.iter().filter(|read| read.is_choice());
    marks.all(|read| read.mark == Some(b','))
}

/// The mark of a text whose records are `all` of these by each of [`MARKS`].
///
/// Blanks are in values too, and a tab is one of them. So they count beside a mark only where
/// they make a table and no tab does: with a sign, or when no mark makes one. With a sign the first
/// line may lack a name: a data frame that is printed has none over the numbers of its rows. Of the
/// marks that no sign tells apart, one that gives fewer columns than the last that is `asked` for by
/// its position is not it.
///
/// # Errors
///
/// Why none is taken.
pub(super) fn settle(mut all: Vec<Signs>, asked: Asked) -> Result<Option<u8>, NoMark> {
    all.retain(|read| read.after_mark != AfterMark::Each);
    let has_tabs = (all.iter()).any(|read| {
        read.is_choice() && read.mark == Some(b'\t') && (read.is_table || read.is_whole)
    });
    let can_be = |read: &&Signs| match read.mark {
        None => {
            let is_printed = || read.is_whole && read.strength(&all).is_some();
            read.can && !has_tabs && (read.is_table || is_printed())
        }
        Some(_) => read.can,
    };
    let choices: Vec<(&Signs, Option<Strength>)> = (all.iter())
        .filter(can_be)
        .map(|read| (read, read.strength(&all)))
        .collect();
    let of = |strength: Strength| -> Vec<&Signs> {
        let has = choices.iter().filter(|(_, has)| *has == Some(strength));
        has.map(|&(read, _)| read).collect()
    };
    let mark = match (&of(Strength::Strong)[..], &of(Strength::Weak)[..]) {
        ([one], _) => one.mark,
        ([], [one]) if one.mark.is_some() || has_only_commas(&all) => one.mark,
        _ => without_a_sign(&choices, &all, asked)?,
    };
    // A mark that is in names and between them too: `Acme "Foo, Bar" Inc,Beta`.
    let outside = all
        .iter()
        .find_map(|read| read.in_brackets.filter(|(_, outside)| *outside));
    match (mark, outside) {
        (None, Some((at, _))) => Err(in_brackets(at, &all)),
        _ => Ok(mark),
    }
}

/// The mark where the signs say none alone: the only one that is left, or no answer.
fn without_a_sign(
    choices: &[(&Signs, Option<Strength>)],
    all: &[Signs],
    asked: Asked,
) -> Result<Option<u8>, NoMark> {
    let has_table = choices
        .iter()
        .any(|(read, _)| read.mark.is_some() && read.is_table);
    let mut left: Vec<&Signs> = (choices.iter())
        .filter(|(read, strength)| read.mark.is_some() || !has_table || strength.is_some())
        .map(|&(read, _)| read)
        .collect();
    let has_asked = |read: &&Signs| read.columns() >= asked.last;
    if left.iter().all(|read| read.mark.is_some()) && left.iter().any(has_asked) {
        left.retain(has_asked);
    }
    match left[..] {
        [one] => Ok(one.mark),
        [] if can_be_blanks(all) => Ok(None),
        [] => match all.iter().find_map(|read| read.in_brackets) {
            Some((at, _)) => Err(in_brackets(at, all)),
            None => Ok(None),
        },
        _ => Err(NoMark::Several(left.iter().map(|read| read.mark).collect())),
    }
}

fn can_be_blanks(all: &[Signs]) -> bool {
    all.iter().any(|read| read.mark.is_none() && read.can)
}

fn in_brackets(at: usize, all: &[Signs]) -> NoMark {
    NoMark::InBrackets {
        at,
        or_blanks: can_be_blanks(all),
    }
}

/// What is right before the tabs of the first records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterMark {
    /// Another mark before the first tab of each, and a tab, or the end, after each such mark:
    /// `1,<tab>2`, as a program prints `"%d,\t%d"`.
    Each,
    /// Another mark before the first tab of each: `Verdi, Inc.,<tab>Bianchi`.
    First,
    No,
}

impl AfterMark {
    fn of(grid: &Grid<'_>) -> Self {
        let mut found = Self::Each;
        for row in grid.rows() {
            let line = row.record.text;
            let before = find(b'\t', line).map(|tab| line[..tab].trim_ascii_end());
            let mark = before.and_then(|before| before.last().copied());
            match mark.filter(|mark| matches!(mark, b',' | b';' | b'|')) {
                None => return Self::No,
                Some(mark) if !is_before_tabs(line, mark) => found = Self::First,
                Some(_) => {}
            }
        }
        found
    }
}

/// Whether a tab, or the end, is after each `mark` of `line` that is in no quoted cell.
fn is_before_tabs(line: &[u8], mark: u8) -> bool {
    let mut quoted = false;
    let mut marks = line.iter().enumerate().filter(|&(_, &b)| {
        quoted ^= b == b'"';
        b == mark && !quoted
    });
    marks.all(|(at, _)| {
        let after = line[at + 1..].iter().find(|&&b| b != b' ');
        after.is_none_or(|&b| matches!(b, b'\t' | b'\r'))
    })
}

/// Whether `line` has a `mark` that is in no bracket and in no text in quotes.
fn is_outside(line: &[u8], mark: u8) -> bool {
    let mut within = Within::default();
    line.iter().any(|&b| {
        let is_in = within.quote.is_some() || within.brackets.iter().any(|&open| open > 0);
        within.pass(b);
        b == mark && !is_in
    })
}

/// Whether one of the first two fields of `row` ends inside a bracket, or a text in quotes, that
/// is closed after it: no table has such a name. `1 2 {'weight': 3, 'year': 2020}`, as `NetworkX`
/// writes it, and `anna bruno "hello, world"` are no rows of the comma, and `(1, 2)` is none of
/// blanks.
fn cuts_a_bracket(row: &Row<'_, '_>) -> bool {
    let line = row.record.text;
    if !line
        .iter()
        .any(|b| matches!(b, b')' | b']' | b'}' | b'"' | b'\''))
    {
        return false;
    }
    let ends: Vec<usize> = row.ends().take(2).collect();
    let (mut within, mut at_ends) = (Within::default(), Vec::with_capacity(2));
    line.iter().enumerate().any(|(at, &b)| {
        at_ends.extend(ends.iter().filter(|&&end| end == at).map(|_| within));
        within.pass(b);
        at_ends.iter().any(|end| end.is_left_at(&within))
    })
}

/// Whether `row` has an integer at both `ends`, and another field.
fn has_integer_ends(row: &Row<'_, '_>, ends: [usize; 2]) -> bool {
    let is_integer = |at: usize| row.value(at).is_some_and(is_digits);
    ends.into_iter().all(is_integer) && row.fields.is_none_or(|fields| fields > 2)
}

/// Whether `line` has only digits and blanks before a comma.
fn has_groups_of_digits(line: &[u8]) -> bool {
    let before = find(b',', line).map(|comma| &line[..comma]);
    before.is_some_and(|text| text.iter().all(|&b| b.is_ascii_digit() || is_blank(b)))
}

/// Whether every comma of `row` that is not between quotes is in a number, and none in one of the
/// `ends` but that of an integer with a fraction of zeros: `10,0`.
fn has_commas_in_numbers(row: &Row<'_, '_>, ends: [usize; 2]) -> bool {
    if !row.record.text.contains(&b',') {
        return true;
    }
    let is_number = |at: usize, cell: Cell<'_>| {
        let value = cell.value;
        let may_be_node = ends.contains(&at) && decimal_id(value).is_none();
        let is_number = || Numbers::is_one(value) || Numbers::is_amount(value);
        cell.is_quoted || !value.contains(&b',') || is_number() && !may_be_node
    };
    row.fields.is_some() && row.every(is_number)
}

/// Whether the first word of every row after the first starts a list by its `:`: `0: 1` may be an
/// edge by the colon, a node and its neighbours, or have the name `0:`. A word that opens a quote or a
/// bracket is none, nor is one with the `mark` in it: `1,2,{'weight': 3}`.
pub(super) fn starts_with_colons(grid: &Grid<'_>) -> bool {
    let has_colon = |row: Row<'_, '_>| {
        let words = row.record.text.trim_ascii_start();
        let word = words.split(|&b| is_blank(b)).next().unwrap_or_default();
        let has_mark = grid.mark.is_some_and(|mark| word.contains(&mark));
        let opens = word.first().is_some_and(|first| b"\"'([{".contains(first));
        word.ends_with(b":") && !has_mark && !opens
    };
    // What the first line names says nothing, but where it is alone.
    let from = usize::from(grid.len() > 1);
    grid.mark != Some(b':') && grid.len() > 0 && grid.rows().skip(from).all(has_colon)
}
