// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the first line of a table is: its names, or a row, or a title above it.
//!
//! [`first_line`] is the one place where a line is taken for a header; the table of its cases is
//! there and in `docs/spec/graph-semantics.md` § 2.3.

use super::arrow::Arrow;
use super::grid::{Body, COLUMNS, Row};
use super::lists::parts;
use super::value::{is_figure, is_mark, is_word};
use crate::text::FirstLine;
use crate::text::header::{is_known, says_pair, says_role};
use crate::text::missing::is_none;
use crate::text::options::has_no_name;

/// What the caller says of the columns, for a line that may name them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Said<'a> {
    /// The names of the columns that are asked for.
    pub(super) named: &'a [&'a str],
    /// The places of the source and the target when there is no header.
    pub(super) ends: [usize; 2],
    /// Whether the first line is all of the text.
    pub(super) is_only: bool,
}

/// What the first of the records `lines` is, whether a header and how that is known. The first case that
/// holds decides. Beside a word it is a guess, but for a header of the cases 1 and 5 without a
/// figure, and a row by a mark:
///
/// 1. It has a name that says a role or a direction, or it is made of the names asked for: a
///    header.
/// 2. It has a figure, a number or a date, and no word: a row.
/// 3. It is the only line, its quotes are out of place, or one of its ends is a figure: a row.
/// 4. One of its ends, or a part of a list there, is an end of a row too, or a column has one mark
///    or an arrow in it and in every row, as the `->` of `anna -> bruno`: a row.
/// 5. It has a word in a column where every row has a figure, or no arrow and no other mark where
///    every row has an arrow: a header. So it is where it has no digit and an end of every row has one,
///    but `EGFR,MYC` over `TP53,BRCA1` may be a row: it is a guess.
/// 6. An end of it has a digit where that end of a row has one, as in `user1`, and none of its
///    ends is empty: a row.
/// 7. It has a figure: a row.
/// 8. Else its words do not say it: a header where a mark separates the fields, which is what a
///    program writes, or where it is empty at an end, or lacks in a column what every row has there,
///    a value, or a digit over two rows or more; and a row where blanks do, which is what a person
///    writes.
pub(super) fn first_line(lines: Body<'_, '_>, said: Said<'_>) -> (bool, FirstLine) {
    let Some(line) = lines.all().next() else {
        return (false, FirstLine::Guessed);
    };
    if is_of_names(&line, said) {
        return (true, FirstLine::Sure);
    }
    let rows = Under::of(&line, lines, said.ends);
    if let Some(known) = is_row_by(&line, &rows, said) {
        (false, known)
    } else if line.first_values().any(is_figure) {
        (rows.has_word_over_figures, FirstLine::Guessed)
    } else if rows.has_word_over_figures || rows.have_arrows && !line.first_values().any(is_mark) {
        (true, FirstLine::Sure)
    } else {
        let lacks_end = (said.ends.into_iter()).any(|end| line.value(end) == Some(b""));
        let is_header = lines.grid.mark.is_some()
            || lacks_end
            || rows.have_what_it_lacks
            || rows.have_digits && !has_digit(line.record.text);
        (is_header, FirstLine::Guessed)
    }
}

/// Whether one of the cases 2, 3, 4 and 6 of [`first_line`] says that `line`, with these `rows`
/// under it, is a row, and how that is known.
fn is_row_by(line: &Row<'_, '_>, rows: &Under, said: Said<'_>) -> Option<FirstLine> {
    let at_ends = || said.ends.into_iter().filter_map(|end| line.value(end));
    // After the first columns a value without a digit is a word: the forms of all would take long.
    let is_word_there = |value: &[u8]| !has_digit(value) && !is_none(value);
    let has_word =
        || line.first_values().any(is_word) || line.values().skip(COLUMNS).any(is_word_there);
    let has_figures_only = line.first_values().any(is_figure) && !has_word();
    if has_figures_only || rows.has_mark_again {
        return Some(FirstLine::Sure);
    }
    // Without an end it is no valid row, and `user1,,` may be names.
    let lacks_end = at_ends().any(<[u8]>::is_empty);
    let is_row = said.is_only
        || line.fields.is_none()
        || at_ends().any(is_figure)
        || rows.has_end_again
        || rows.has_digit_at_end && !rows.has_word_over_figures && !lacks_end;
    is_row.then_some(FirstLine::Guessed)
}

fn has_digit(value: &[u8]) -> bool {
    value.iter().any(u8::is_ascii_digit)
}

/// What the rows under the first line say of it.
struct Under {
    /// Whether an end of it is an end of a row.
    has_end_again: bool,
    /// Whether a column has one mark, or an arrow, in it and in every row.
    has_mark_again: bool,
    /// Whether an end of it has a digit where that end of a row has one.
    has_digit_at_end: bool,
    /// Whether it has a word in a column where every row has a figure.
    has_word_over_figures: bool,
    /// Whether both ends of it are words where every row has a figure.
    has_words_at_ends: bool,
    /// Whether every row has a digit at an end; anywhere, where it has more or fewer fields.
    have_digits: bool,
    /// Whether every row has a value in a column where it is empty; or two rows or more, and each
    /// of them, have a digit in one where it has a word without.
    have_what_it_lacks: bool,
    /// Whether every row has an arrow that no name has.
    have_arrows: bool,
}

impl Under {
    fn of(line: &Row<'_, '_>, lines: Body<'_, '_>, ends: [usize; 2]) -> Self {
        let rows = || lines.all().skip(1);
        let at = |end: usize| line.value(end).filter(|value| !value.is_empty());
        let names: Vec<&[u8]> = (ends.into_iter().filter_map(at))
            .flat_map(|name| std::iter::once(name).chain(parts(name)))
            .collect();
        let has_digit_at = |row: Row<'_, '_>| {
            ends.into_iter().any(|end| {
                let has = |value: Option<&[u8]>| value.is_some_and(has_digit);
                has(row.value(end)) && has(line.value(end))
            })
        };
        let is_same = |at: usize, mark: &[u8]| {
            rows().all(|row| row.value(at).is_none_or(|value| value == mark))
        };
        let is_of_figures = |at: usize| {
            let values = || rows().filter_map(move |row| row.value(at));
            let mut values = values().filter(|value| !is_none(value)).peekable();
            values.peek().is_some() && values.all(is_figure)
        };
        // The rows are read at each of them.
        let columns = || line.first_values().enumerate();
        // `de luca r0` between blanks is of three.
        let is_like = |row: &Row<'_, '_>| row.fields == line.fields;
        // `x5` under `home` may be a value as it is; so many are none by chance.
        let are_some = rows().nth(1).is_some();
        let has_digit_in = |columns: &[usize]| {
            let has = |row: Row<'_, '_>| match is_like(&row) {
                true => (columns.iter().filter_map(|&at| row.value(at))).any(has_digit),
                false => has_digit(row.record.text),
            };
            rows().any(|row| is_like(&row)) && rows().all(has)
        };
        let has_every_row =
            |at: usize| rows().all(|row| row.value(at).is_some_and(|value| !value.is_empty()));
        let is_over_figures = |(at, name): (usize, &[u8])| is_word(name) && is_of_figures(at);
        let is_arrow =
            |body: Body<'_, '_>| Arrow::of(body).is_some_and(|arrow| !arrow.may_be_in_names);
        Self {
            has_end_again: rows().any(|row| {
                let has = |value: &[u8]| !value.is_empty() && names.contains(&value);
                ends.into_iter().any(|end| row.value(end).is_some_and(has))
            }),
            has_mark_again: columns().any(|(at, value)| is_mark(value) && is_same(at, value))
                || is_arrow(lines),
            has_digit_at_end: rows().any(has_digit_at),
            has_word_over_figures: columns().any(is_over_figures),
            has_words_at_ends: (ends.into_iter())
                .all(|end| at(end).is_some_and(|name| is_over_figures((end, name)))),
            have_digits: has_digit_in(&ends),
            have_what_it_lacks: columns().any(|(at, value)| match value.is_empty() {
                true => has_every_row(at),
                false => are_some && !has_digit(value) && has_digit_in(&[at]),
            }),
            have_arrows: is_arrow(lines.below(1)),
        }
    }
}

/// The first case of [`first_line`]: whether a word of `line` is a name, whatever is under it.
pub(super) fn is_of_names(line: &Row<'_, '_>, said: Said<'_>) -> bool {
    has_known_name(line) || is_named(line, said)
}

/// Whether `line` names both ends of an edge: a whole pair of names that say a direction, or both
/// of those that are asked for.
pub(super) fn names_ends(line: &Row<'_, '_>, asked: [Option<&str>; 2]) -> bool {
    let is_there = |asked: Option<&str>| {
        asked.is_some_and(|name| {
            let mut values = line.values();
            values.any(|value| value.eq_ignore_ascii_case(name.as_bytes()))
        })
    };
    says_pair(names_of(line)) || asked.into_iter().all(is_there)
}

fn names_of<'a>(line: &Row<'_, 'a>) -> impl Iterator<Item = &'a str> + Clone {
    (line.values()).map(|name| str::from_utf8(name).unwrap_or_default())
}

/// Whether a field of `line` is a name that no value is: `weight`, a name of the three pairs that
/// programs write, or `Unnamed: 0`, which pandas gives a blank cell of a header. Another pair of
/// names that say a direction is one when it is whole: `child` alone is a word.
fn has_known_name(line: &Row<'_, '_>) -> bool {
    let of_pandas = |name: &str| !name.trim().is_empty() && has_no_name(name);
    names_of(line).any(|name| is_known(name) || says_role(name) || of_pandas(name))
        || says_pair(names_of(line))
}

/// Whether `line` is made of the names that are asked for: it has one of them, when it is the
/// only line; else its fields are exactly these, or one of them is not a number. Any other line
/// of numbers is a row, as in a text without a header; a line of words may be either, and is
/// taken as a header so that a name it lacks is refused with the names it has.
fn is_named(line: &Row<'_, '_>, said: Said<'_>) -> bool {
    let same = |value: &[u8], name: &str| value.eq_ignore_ascii_case(name.as_bytes());
    let holds = |name: &&str| line.values().any(|value| same(value, name));
    if said.is_only {
        return said.named.iter().any(holds);
    }
    let is_one = |value: &[u8]| said.named.iter().any(|name| same(value, name));
    !said.named.is_empty()
        && (line.values().any(|value| !is_number(value))
            || said.named.iter().all(holds) && line.values().all(is_one))
}

/// Whether a field is a number, or a hexadecimal one after `0x`.
fn is_number(value: &[u8]) -> bool {
    let is_float = str::from_utf8(value).is_ok_and(|t| t.trim().parse::<f64>().is_ok());
    is_float || value.len() > 2 && value[..2].eq_ignore_ascii_case(b"0x") && is_figure(value)
}

/// The columns that the first record names, and the place of the record that names them all, when
/// those before it are a title: they leave out all names but one, or two or more beside that of the
/// first column, which pandas leaves out for its index, and that line may name the columns, or is
/// one only as their names. A line of one name fewer than the next one is a title too where only the
/// next is surely a header.
pub(super) fn under_title(lines: Body<'_, '_>, said: Said<'_>) -> Option<(usize, usize)> {
    let has = |row: &Row<'_, '_>, from: usize| {
        let values = row.values().skip(from);
        values.filter(|value| !value.is_empty()).count()
    };
    let nothing = Said {
        named: &[],
        is_only: false,
        ..said
    };
    let first = lines.all().next()?;
    let width = |row: &Row<'_, '_>| row.fields.unwrap_or(row.values().len());
    let (named, cells) = (has(&first, 0), width(&first));
    let next = lines.all().nth(1)?;
    // `,from,to` under `Payments,,`: no row is without its first node.
    let has_blank_first = || {
        let mut values = next.values();
        values.next() == Some(b"") && has(&next, 1) > 0 && !next.first_values().any(is_figure)
    };
    let is_sure = |lines| first_line(lines, nothing) == SURE_HEADER;
    let is_header = || has_blank_first() || !is_sure(lines) && is_sure(lines.below(1));
    let asks_for_one = Said {
        is_only: true,
        ..said
    };
    let may_be_words = || first.first_values().any(is_word) && !is_of_names(&first, asks_for_one);
    if width(&next) == cells + 1 && may_be_words() && is_header() {
        return Some((named, 1));
    }
    // `Our friends` over `who whom`, between blanks. One row of words over figures may be a row.
    let names_ends = || {
        let is_over_figures = || {
            lines.grid.mark.is_none()
                && lines.all().nth(3).is_some()
                && Under::of(&next, lines.below(1), said.ends).has_words_at_ends
        };
        says_pair(names_of(&next)) || !next.first_values().any(is_figure) && is_over_figures()
    };
    if width(&next) == cells && may_be_words() && names_ends() {
        return Some((named, 1));
    }
    if cells < 2 || has_known_name(&first) || !(named == 1 || has(&first, 1) + 2 < cells) {
        return None;
    }
    let has_words = || has(&next, 0) > 0 && !next.first_values().any(is_figure);
    // `Payments,,` and not `,,score`.
    let starts = first.value(0) != Some(b"");
    let is_all = first.fields.is_some_and(|fields| fields <= COLUMNS);
    if named == 1 && starts && is_all && width(&next) == cells && has_words() {
        return Some((named, 1));
    }
    let is_whole = |row: &Row<'_, '_>| has(row, 0) == row.values().len();
    let (at, line) = (1..)
        .zip(lines.all().skip(1))
        .find(|(_, row)| is_whole(row))?;
    let below = lines.below(at);
    let has_figure = line.first_values().any(is_figure);
    // `anna;bruno;;;7` over `carla;dora;x;y;3` has two names and is no title of them.
    let names = || match has_figure && named > 1 {
        true => starts && first_line(below, nothing).0,
        false => (starts || !has_figure) && may_name(below, said.ends),
    };
    let is_title = width(&line) == cells && names();
    is_title.then_some((named, at))
}

/// Whether the first of `lines` may name the columns: no sign says that it is a row.
pub(super) fn may_name(lines: Body<'_, '_>, ends: [usize; 2]) -> bool {
    let said = Said {
        named: &[],
        ends,
        is_only: false,
    };
    let line = lines.all().next();
    line.is_some_and(|line| {
        let is_row = || is_row_by(&line, &Under::of(&line, lines, ends), said).is_some();
        is_of_names(&line, said) || !is_row()
    })
}

/// What [`first_line`] says of a line whose words are the names of columns.
const SURE_HEADER: (bool, FirstLine) = (true, FirstLine::Sure);

/// Whether the first record may be the names of all the columns but one of the `body` under it,
/// each row of which has a field more: it `is_header`, or one of its fields is no figure, or it
/// numbers the columns from 0 over rows that are numbered from 0, as pandas writes a table without
/// names.
pub(super) fn is_short(line: &Row<'_, '_>, body: Body<'_, '_>, is_header: bool) -> bool {
    let Some(names) = line.fields.filter(|&names| names > 1) else {
        return false;
    };
    if body.is_empty() || !body.rows().all(|row| row.fields == Some(names + 1)) {
        return false;
    }
    let is_place =
        |at: usize, value: &[u8]| str::from_utf8(value).is_ok_and(|value| value == at.to_string());
    let numbers_columns = || {
        (0..)
            .zip(line.values())
            .all(|(at, value)| is_place(at, value))
    };
    let numbers_rows = || {
        let mut rows = (0..).zip(body.values(0));
        body.rows().count() > 1 && rows.all(|(at, (_, value))| is_place(at, value))
    };
    is_header
        || line.first_values().any(|value| !is_figure(value))
        || names <= COLUMNS && numbers_columns() && numbers_rows()
}
