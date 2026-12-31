// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A mark between the two nodes of an edge, as people print one: `0 -> 1`, `Anna Rossi -- Bruno
//! Verdi`.

use std::ops::Range;

use super::grid::{Body, COLUMNS, Cell, Row};
use super::reading::Edit;
use super::value::{is_figure, is_mark};

/// Where an arrow points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Points {
    ToSecond,
    ToFirst,
    /// To both of the nodes, or to none.
    NoWhere,
}

/// The arrows that a text may have in it, a longer one before each that is a part of it.
const IN_TEXT: [&str; 12] = [
    "<->", "<=>", "\u{2194}", "-->", "==>", "<--", "<==", "->", "=>", "\u{2192}", "<-", "\u{2190}",
];

/// Marks that names have too, as `Home > Kitchen` and `Hey Jude \u{2013} The Beatles`.
const IN_NAMES: [&str; 5] = [" > ", " < ", "--", " \u{2013} ", " \u{2014} "];

/// The lines without a head that a column by itself may have between two nodes.
const LINES: [&str; 3] = ["--", "\u{2013}", "\u{2014}"];

/// Where `arrow` points.
fn points(arrow: &str) -> Points {
    let has = |heads: [char; 3]| arrow.contains(heads);
    match (
        has(['<', '\u{2190}', '\u{2194}']),
        has(['>', '\u{2192}', '\u{2194}']),
    ) {
        (false, true) => Points::ToSecond,
        (true, false) => Points::ToFirst,
        _ => Points::NoWhere,
    }
}

/// `value`, where it is an arrow by itself.
fn as_arrow(value: &[u8]) -> Option<&str> {
    const HEADS: [char; 5] = ['<', '>', '\u{2190}', '\u{2192}', '\u{2194}'];
    let mark = str::from_utf8(value).ok().filter(|_| is_mark(value))?;
    let is_line = LINES.iter().any(|line| mark.starts_with(line))
        && mark.trim_matches(['-', '\u{2013}', '\u{2014}']).is_empty();
    (mark.contains(HEADS) || is_line).then_some(mark)
}

/// The arrow that `text` has in it between two names, with what is before it and after it.
fn arrow_in(text: &str) -> Option<([&str; 2], &str)> {
    let arrow = (IN_TEXT.iter().chain(&IN_NAMES)).find(|arrow| text.contains(*arrow))?;
    let (before, after) = text.split_once(arrow)?;
    let is_end = |c: char| c.is_whitespace() || "<>-=".contains(c);
    let sides = [before, after].map(|side| side.trim_matches(is_end));
    (!sides.contains(&"")).then_some((sides, arrow.trim()))
}

/// An arrow that every row has.
#[derive(Clone, Debug)]
pub(super) struct Arrow {
    /// Its column in the first row.
    pub(super) at: usize,
    /// The one of the first row.
    pub(super) text: String,
    /// Whether it is the whole column in each row, between two others.
    pub(super) is_alone: bool,
    /// Whether names have such a mark too.
    pub(super) may_be_in_names: bool,
    /// Where it points in every row; `None` where that is not the same.
    pub(super) points: Option<Points>,
    /// What may be written in its place, each with the two columns that the names then have: the
    /// mark that separates the fields, where only two names are around it, and a blank, where it is
    /// in a word. None where a cell has quotes and another has none.
    pub(super) instead: Vec<(Edit, [usize; 2])>,
}

impl Arrow {
    /// The arrow that every row of `body` has, between two of its columns or in its text between
    /// two names.
    pub(super) fn of(body: Body<'_, '_>) -> Option<Self> {
        let first = body.rows().next()?;
        Self::alone(body, first).or_else(|| Self::within(body, first))
    }

    /// One that is a column by itself.
    fn alone(body: Body<'_, '_>, first: Row<'_, '_>) -> Option<Self> {
        let fields = first.fields?.min(COLUMNS);
        let is_column = |&at: &usize| {
            body.rows().all(|row| {
                let has = |at: usize| row.value(at).is_some_and(|value| !value.is_empty());
                row.value(at).and_then(as_arrow).is_some() && has(at - 1) && has(at + 1)
            })
        };
        let at = (1..fields.saturating_sub(1)).find(is_column)?;
        let arrows = || body.rows().filter_map(|row| as_arrow(row.value(at)?));
        let sides: Option<Vec<[&str; 2]>> = body.rows().map(|row| sides(body, row, at)).collect();
        // A name of two words is of two columns between blanks: a mark makes one of it.
        let names = sides.filter(|sides| are_names(sides) && has_blanks(sides));
        Some(Self {
            at,
            text: arrows().next()?.to_owned(),
            is_alone: true,
            may_be_in_names: false,
            points: one_direction(arrows().map(points)),
            instead: names.and_then(|_| by_mark(body, at)).into_iter().collect(),
        })
    }

    /// One in the text of a cell, or of a line between blanks.
    fn within(body: Body<'_, '_>, first: Row<'_, '_>) -> Option<Self> {
        let has_both =
            |value: &[u8]| str::from_utf8(value).is_ok_and(|text| arrow_in(text).is_some());
        let at = first.values().position(has_both).or_else(|| {
            // Between blanks no cell has both names of `anna -- elsa Verdi` and of `7 ->b`.
            let is_line = body.grid.mark.is_none() && has_both(first.record.text);
            let is_part = |value| as_arrow(value).is_some() || joined(value).is_some();
            is_line.then(|| first.values().position(is_part))?
        })?;
        let sides: Vec<[&str; 2]> = (body.rows())
            .map(|row| sides(body, row, at))
            .collect::<Option<_>>()?;
        let arrows = || (body.rows()).filter_map(|row| Some(arrow_of(body, row, at)?.1));
        let is_one = sides.iter().flatten().all(|side| arrow_in(side).is_none());
        let quoted = |is: bool| {
            let mut cells = body.rows().filter_map(|row| cell_of(body, row, at));
            cells.all(|cell| cell.is_quoted == is)
        };
        let (is_bare, is_quoted) = (quoted(false), quoted(true));
        let mark = (is_one && are_names(&sides)).then(|| match is_quoted {
            true => cut_cells(body, at),
            false if is_bare => by_mark(body, at),
            false => None,
        });
        let mark = mark.flatten();
        // In a line of one word a comma says the same.
        let is_word = mark.is_some() && first.fields == Some(1);
        let blank = in_word(body, at).filter(|_| is_one && is_bare && !is_word);
        Some(Self {
            at,
            text: arrows().next()?.to_owned(),
            is_alone: false,
            may_be_in_names: arrows().any(|arrow| !IN_TEXT.contains(&arrow)),
            points: one_direction(arrows().map(points)),
            instead: mark.into_iter().chain(blank).collect(),
        })
    }

    /// Whether an edge goes from the first to the second of its nodes in every row.
    pub(super) fn is_directed(&self) -> bool {
        self.points == Some(Points::ToSecond)
    }

    /// Whether it compares: `TP53 d1 < 5` has a number after it in every row, and not before it.
    pub(super) fn compares(&self, body: Body<'_, '_>) -> bool {
        let of_figures = |at: usize| body.values(at).all(|(_, value)| is_figure(value));
        let is_sign = body
            .values(self.at)
            .all(|(_, value)| matches!(value, b"<" | b">" | b"<=" | b">="));
        self.is_alone && is_sign && of_figures(self.at + 1) && !of_figures(self.at - 1)
    }

    /// Where the arrow of `row` is in its line.
    pub(super) fn place_in(&self, body: Body<'_, '_>, row: Row<'_, '_>) -> Option<Range<usize>> {
        let (_, arrow) = arrow_of(body, row, self.at)?;
        let from = match body.grid.mark {
            None => 0,
            Some(_) => row.ends().nth(self.at)? - row.value(self.at)?.len(),
        };
        let line = str::from_utf8(&row.record.text[from..]).ok()?;
        let at = from + line.find(arrow)?;
        Some(at..at + arrow.len())
    }

    /// The columns beside it, where it is one.
    pub(super) fn beside(&self) -> Option<[usize; 2]> {
        self.is_alone.then(|| [self.at - 1, self.at + 1])
    }
}

/// Whether the arrow that is in the word `value`, and is not all of it, starts it; `None` where it has
/// none.
fn joined(value: &[u8]) -> Option<bool> {
    let word = str::from_utf8(value)
        .ok()
        .filter(|_| as_arrow(value).is_none())?;
    let arrow = IN_TEXT
        .iter()
        .chain(&["--"])
        .find(|arrow| word.contains(*arrow))?;
    Some(word.starts_with(arrow))
}

/// A blank, which makes two words of the column `at` between blanks, or parts its arrow from the name:
/// where that word is of one form in every row. The columns are those of the two names then.
fn in_word(body: Body<'_, '_>, at: usize) -> Option<(Edit, [usize; 2])> {
    let form = |row: Row<'_, '_>| row.value(at).and_then(joined);
    let starts = form(body.rows().next().filter(|_| body.grid.mark.is_none())?)?;
    let ends = match starts {
        true => [at.checked_sub(1)?, at],
        false => [at, at + 1],
    };
    body.rows()
        .all(|row| form(row) == Some(starts))
        .then_some((Edit::InPlaceOfArrow(b' '), ends))
}

/// The one direction of all, if they have one.
fn one_direction(mut all: impl Iterator<Item = Points>) -> Option<Points> {
    let first = all.next()?;
    all.all(|other| other == first).then_some(first)
}

/// The text of `row` that has the arrow of the column `at` in it, cut at the arrow: that cell, or
/// between blanks the line, since nothing but quotes tells there a name of two words from two
/// columns.
fn arrow_of<'a>(
    body: Body<'_, 'a>,
    row: Row<'_, 'a>,
    at: usize,
) -> Option<([&'a str; 2], &'a str)> {
    let cell = cell_of(body, row, at)?;
    let text = match body.grid.mark {
        None if !cell.is_quoted => row.record.text,
        _ => cell.value,
    };
    arrow_in(str::from_utf8(text).ok()?)
}

/// The cell of the column `at`, or the only one of a line between blanks that is all in quotes.
fn cell_of<'a>(body: Body<'_, 'a>, row: Row<'_, 'a>, at: usize) -> Option<Cell<'a>> {
    let is_line = body.grid.mark.is_none() && row.fields == Some(1);
    row.cell(if is_line { 0 } else { at })
}

fn sides<'a>(body: Body<'_, 'a>, row: Row<'_, 'a>, at: usize) -> Option<[&'a str; 2]> {
    arrow_of(body, row, at).map(|(sides, _)| sides)
}

/// Whether each side of the arrows is one name: `10:30 anna` and `1 5` are more.
fn are_names(sides: &[[&str; 2]]) -> bool {
    let is_name = |side: &&str| {
        let mut words = side.split_whitespace();
        words.clone().count() == 1 || words.all(|word| word.contains(char::is_alphabetic))
    };
    !sides.is_empty() && sides.iter().flatten().all(is_name)
}

fn has_blanks(sides: &[[&str; 2]]) -> bool {
    (sides.iter().flatten()).any(|side| side.contains(char::is_whitespace))
}

/// The mark that separates the fields, or one that no line has, which makes two columns of a line;
/// and the columns of the two names. The fields before that of the arrow stay.
fn by_mark(body: Body<'_, '_>, at: usize) -> Option<(Edit, [usize; 2])> {
    let is_free = |mark: &u8| body.rows().all(|row| !row.record.text.contains(mark));
    let (mark, ends) = match body.grid.mark {
        None => ((*b",;\t|").into_iter().find(is_free)?, [0, 1]),
        Some(mark) => (mark, [at, at + 1]),
    };
    Some((Edit::InPlaceOfArrow(mark), ends))
}

/// Two cells between quotes for each one of the column `at`, where the arrow and the blanks around
/// it are the same in every row.
fn cut_cells(body: Body<'_, '_>, at: usize) -> Option<(Edit, [usize; 2])> {
    let between = |row: Row<'_, '_>| {
        let text = str::from_utf8(row.value(at)?).ok()?;
        let ([before, after], _) = arrow_in(text)?;
        let from = text.find(before)? + before.len();
        Some(text[from..text.rfind(after)?].to_owned())
    };
    let arrow = between(body.rows().next()?)?;
    let is_same = |row| between(row).is_some_and(|other| other == arrow);
    let mark = body.grid.mark.unwrap_or(b' ');
    (body.rows().all(is_same)).then_some((Edit::CutCells { arrow, mark }, [at, at + 1]))
}

/// The mark that ends every value of the column `at`, as the `:` of `a.80 > b.443: Flags` and the
/// `;` of `"a" -> "b";`: it is of the line, and no part of the names.
pub(super) fn mark_after(body: Body<'_, '_>, at: usize) -> Option<u8> {
    let last = |value: &[u8]| value.last().copied().filter(|_| value.len() > 1);
    let mut values = body.values(at).map(|(_, value)| last(value));
    let first = values
        .next()?
        .filter(|mark| matches!(mark, b':' | b';' | b','))?;
    values.all(|mark| mark == Some(first)).then_some(first)
}

/// The first column but the `ends` whose every value has an arrow in it, and that of its first
/// value: the edges may be there.
pub(super) fn beside_ends(body: Body<'_, '_>, ends: [usize; 2]) -> Option<(usize, String)> {
    let arrow = |value: &[u8]| {
        let (_, arrow) = arrow_in(str::from_utf8(value).ok()?)?;
        IN_TEXT.contains(&arrow).then(|| arrow.to_owned())
    };
    let first = body.rows().next().filter(|_| body.grid.mark.is_some())?;
    (first.values().enumerate())
        .filter(|(at, _)| !ends.contains(at))
        .filter_map(|(at, value)| Some((at, arrow(value)?)))
        .find(|&(at, _)| body.values(at).all(|(_, value)| arrow(value).is_some()))
}
