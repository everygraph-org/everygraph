// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The first records of a text cut into cells by one mark: what every other part of the layout
//! looks at, so that no line is cut twice for two questions.

use super::Held;
use super::value::Column;
use crate::text::missing::Missing;
use crate::text::parse::{Field, each_field, is_blank, is_empty, is_rule};
use crate::text::records::{End, Records};
use crate::text::tuning::Tuning;
use crate::text::{TextError, widen};

/// Rows that the layout is settled from.
pub(super) const ROWS: usize = 100;

/// The columns of a row whose cells a grid keeps; of the first line, which may have the names, it
/// keeps all. A column after them that is asked for is read from the lines.
pub(super) const COLUMNS: usize = 128;

/// A record of the sample that is not empty.
#[derive(Clone, Copy, Debug)]
pub(super) struct Record<'a> {
    /// The place, from 0, of the line it starts in.
    pub(super) line: usize,
    pub(super) text: &'a [u8],
    /// Where the next record starts.
    pub(super) end: usize,
}

/// The first `most` records of `sample`, the start of a text, that are there whole and not
/// empty, the fields separated by `mark`. `complete` when it is all of the text.
pub(super) fn records<'a>(
    sample: &'a [u8],
    complete: bool,
    mark: Option<u8>,
    most: usize,
    tuning: &Tuning,
) -> Vec<Record<'a>> {
    let rule = Records::new(mark, tuning);
    let mut records = Vec::with_capacity(most);
    let (mut at, mut line) = (0, 0);
    while records.len() < most {
        // A run of empty lines is passed at once: each table that a text may be reads it again.
        let empty = sample[at..].iter().take_while(|&&b| b == b'\n').count();
        (at, line) = (at + empty, line + empty);
        if at == sample.len() {
            break;
        }
        let End::At(len) = rule.end(&sample[at..], complete) else {
            break;
        };
        let record = &sample[at..at + len];
        at += len;
        let text = record.strip_suffix(b"\n").unwrap_or(record);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        if !is_empty(text, None) {
            records.push(Record {
                line,
                text,
                end: at,
            });
        }
        line += record.iter().filter(|&&b| b == b'\n').count();
    }
    records
}

/// The lines among the first records that only draw a rule: they are no records.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Rules {
    /// The place, from 0, of the first of them.
    pub(super) first: Option<usize>,
    /// Those above the first record that is one.
    pub(super) above: u64,
    /// Whether one is right under it.
    pub(super) is_under_first: bool,
}

/// Takes the lines that draw a rule out of the first `records` of a table. None where each does, or
/// where two that have marks alone differ, and one has no more than two in a cell: `++,--` is a row of
/// a table of the strands of DNA.
fn take_rules(records: &mut Vec<Record<'_>>, mark: Option<u8>) -> Rules {
    let is_drawn = |record: &Record<'_>| is_rule(record.text, mark);
    let Some(rule) = records.iter().find(|record| is_drawn(record)).copied() else {
        return Rules::default();
    };
    let is_between = |b: &u8| is_blank(*b) || *b == b'|' || Some(*b) == mark;
    let is_short = |line: &[u8]| line.split(is_between).all(|cell| cell.len() <= 2);
    // A row without a value is `,,` or `-,-`.
    let is_of_none = |b: &u8| b",;|\"-?".contains(b) || is_blank(*b);
    let is_of_marks = |line: &[u8]| {
        line.iter()
            .all(|b| b.is_ascii_punctuation() || is_blank(*b))
            && !line.iter().all(is_of_none)
    };
    let is_a_row = |record: &Record<'_>| {
        record.text != rule.text
            && is_of_marks(record.text)
            && (is_short(record.text) || is_short(rule.text))
    };
    let first = records.iter().position(|record| !is_drawn(record));
    let Some(first) = first.filter(|_| !records.iter().any(is_a_row)) else {
        return Rules::default();
    };
    let is_under_first = records.get(first + 1).is_some_and(is_drawn);
    records.retain(|record| !is_drawn(record));
    Rules {
        first: Some(rule.line),
        above: widen(first),
        is_under_first,
    }
}

/// The number of fields of `line`; `None` for a malformed one.
pub(in crate::text) fn count(line: &[u8], mark: Option<u8>) -> Option<usize> {
    let mut count = 0;
    let whole = each_field(line, mark, |_| count += 1);
    whole.is_ok().then_some(count)
}

/// A cell of a row.
#[derive(Clone, Copy, Debug)]
pub(in crate::text) struct Cell<'a> {
    pub(in crate::text) value: &'a [u8],
    /// Whether it is between quotes.
    pub(in crate::text) is_quoted: bool,
}

impl<'a> Cell<'a> {
    pub(in crate::text) fn of(field: Field, line: &'a [u8]) -> Self {
        Self {
            value: field.value(line),
            is_quoted: field.is_cell(line),
        }
    }
}

/// A record cut into cells.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row<'g, 'a> {
    pub(super) record: Record<'a>,
    /// Its fields; `None` where it is malformed, and its cells are those before the fault.
    pub(super) fields: Option<usize>,
    /// Those that are kept.
    cells: &'g [Field],
    mark: Option<u8>,
    missing: &'g Missing,
}

impl<'a> Row<'_, 'a> {
    /// The cell of `field`, empty where its value is one that is asked to stand for none.
    fn cell_of(&self, field: Field) -> Cell<'a> {
        let cell = Cell::of(field, self.record.text);
        match self.missing.place_of(field, self.record.text) {
            Some(_) => Cell { value: b"", ..cell },
            None => cell,
        }
    }

    /// The cell at `at`, if the row has one.
    pub(super) fn cell(&self, at: usize) -> Option<Cell<'a>> {
        if at < self.cells.len().max(COLUMNS) {
            return (self.cells.get(at)).map(|&field| self.cell_of(field));
        }
        let (mut found, mut place) = (None, 0);
        // The cells before the fault of a malformed line are there.
        let _ = each_field(self.record.text, self.mark, |field| {
            if place == at {
                found = Some(self.cell_of(field));
            }
            place += 1;
        });
        found
    }

    pub(super) fn value(&self, at: usize) -> Option<&'a [u8]> {
        self.cell(at).map(|cell| cell.value)
    }

    /// The values of its first [`COLUMNS`] cells: a question of the form of each is asked of these.
    pub(super) fn first_values(&self) -> impl Iterator<Item = &'a [u8]> + Clone {
        self.values().take(COLUMNS)
    }

    /// The values of the cells that are kept: the first [`COLUMNS`], or all of the first line.
    pub(super) fn values(&self) -> impl ExactSizeIterator<Item = &'a [u8]> + Clone {
        self.cells.iter().map(|&field| self.cell_of(field).value)
    }

    /// The places in the line after each of the first cells.
    pub(super) fn ends(&self) -> impl Iterator<Item = usize> {
        let line = self.record.text;
        self.cells.iter().map(move |field| field.past(line))
    }

    /// Whether it ends with a mark that no value is after, not even `""`.
    pub(super) fn ends_with_mark(&self) -> bool {
        let is_mark = |last: &u8| self.mark == Some(*last);
        self.fields.is_some() && self.record.text.last().is_some_and(is_mark)
    }

    /// Whether each of its cells is between quotes, also after the first [`COLUMNS`].
    pub(super) fn is_quoted(&self) -> bool {
        self.every(|_, cell| cell.is_quoted)
    }

    /// Whether `is` holds for every cell, also after the first [`COLUMNS`].
    pub(super) fn every(&self, is: impl Fn(usize, Cell<'a>) -> bool) -> bool {
        let (mut at, mut all) = (0, true);
        let _ = each_field(self.record.text, self.mark, |field| {
            all = all && is(at, self.cell_of(field));
            at += 1;
        });
        all
    }
}

/// The first records of a text by one mark, or by runs of blanks.
#[derive(Debug)]
pub(super) struct Grid<'a> {
    pub(super) mark: Option<u8>,
    /// The values that are asked to stand for none: their cells are empty.
    missing: Missing,
    records: Vec<Cut<'a>>,
    cells: Vec<Field>,
    pub(super) rules: Rules,
}

/// A record, its fields, and the place of the first of its cells.
type Cut<'a> = (Record<'a>, Option<usize>, usize);

impl<'a> Grid<'a> {
    /// The `records`, cut by `mark`, whose cells that are `missing` are empty. They and their cells
    /// are reserved before they are there: one cell more than the marks of each line, at the most.
    ///
    /// # Errors
    ///
    /// [`TextError::Budget`].
    pub(super) fn of(
        mut records: Vec<Record<'a>>,
        mark: Option<u8>,
        missing: &Missing,
        held: &mut Held<'_>,
    ) -> Result<Self, TextError> {
        let rules = take_rules(&mut records, mark);
        let is_mark = |b: &&u8| mark.map_or_else(|| is_blank(**b), |mark| **b == mark);
        let kept = |at: usize| if at == 0 { usize::MAX } else { COLUMNS };
        let most = |(at, record): (usize, &Record<'_>)| {
            let marks = record.text.iter().filter(is_mark).count();
            (marks + 1).min(kept(at))
        };
        let most: usize = records.iter().enumerate().map(most).sum();
        held.take(widen(
            records.len() * size_of::<Cut<'_>>() + most * size_of::<Field>(),
        ))?;
        let mut grid = Self {
            mark,
            missing: missing.clone(),
            records: Vec::with_capacity(records.len()),
            cells: Vec::with_capacity(most),
            rules,
        };
        for (at, record) in records.into_iter().enumerate() {
            let (mut fields, start) = (0, grid.cells.len());
            let whole = each_field(record.text, mark, |field| {
                if fields < kept(at) {
                    grid.cells.push(field);
                }
                fields += 1;
            });
            let fields = whole.is_ok().then_some(fields);
            grid.records.push((record, fields, start));
        }
        debug_assert!(grid.cells.len() <= most, "a mark is between two fields");
        Ok(grid)
    }

    pub(super) fn len(&self) -> usize {
        self.records.len()
    }

    /// The record at `at`, cut into cells.
    pub(super) fn row(&self, at: usize) -> Option<Row<'_, 'a>> {
        let &(record, fields, start) = self.records.get(at)?;
        let end = self
            .records
            .get(at + 1)
            .map_or(self.cells.len(), |next| next.2);
        Some(Row {
            record,
            fields,
            cells: &self.cells[start..end],
            mark: self.mark,
            missing: &self.missing,
        })
    }

    pub(super) fn rows(&self) -> impl DoubleEndedIterator<Item = Row<'_, 'a>> + Clone {
        (0..self.len()).filter_map(|at| self.row(at))
    }
}

/// The rows of a table, below its header.
#[derive(Clone, Copy, Debug)]
pub(super) struct Body<'g, 'a> {
    pub(super) grid: &'g Grid<'a>,
    /// The first of them.
    pub(super) first: usize,
}

impl<'g, 'a> Body<'g, 'a> {
    /// The first [`ROWS`] of them.
    pub(super) fn rows(self) -> impl Iterator<Item = Row<'g, 'a>> + Clone {
        let end = self.grid.len().min(self.first + ROWS);
        (self.first..end).filter_map(move |at| self.grid.row(at))
    }

    /// All that the grid has of them.
    pub(super) fn all(self) -> impl Iterator<Item = Row<'g, 'a>> + Clone {
        (self.first..self.grid.len()).filter_map(move |at| self.grid.row(at))
    }

    /// Those after the first `rows` of them.
    pub(super) fn below(self, rows: usize) -> Self {
        Self {
            first: self.first + rows,
            ..self
        }
    }

    pub(super) fn is_empty(self) -> bool {
        self.first >= self.grid.len()
    }

    /// The values of the column `at`, each with the line of its row. A row without that cell has
    /// none.
    pub(super) fn values(self, at: usize) -> impl Iterator<Item = (usize, &'a [u8])> + Clone {
        self.rows()
            .filter_map(move |row| Some((row.record.line, row.value(at)?)))
    }

    /// The cells of the column `at`.
    pub(super) fn cells(self, at: usize) -> impl Iterator<Item = Cell<'a>> {
        self.rows().filter_map(move |row| row.cell(at))
    }

    pub(super) fn column(self, at: usize) -> Column<'a> {
        Column::of(self.cells(at))
    }

    /// Whether each row ends with a mark that no value is after.
    pub(super) fn ends_with_marks(self) -> bool {
        self.grid.mark.is_some() && self.rows().all(|row| row.ends_with_mark())
    }

    /// Whether the columns are aligned at their ends, as `to_string()` of pandas and `print()` of R
    /// write them: every line is as long as the `first`, which has blanks where the rows have
    /// their names.
    pub(super) fn is_aligned(self, first: &[u8]) -> bool {
        let letters = |line: &[u8]| line.iter().filter(|&&b| b & 0xC0 != 0x80).count();
        let all = letters(first);
        self.grid.mark.is_none()
            && first.first().is_some_and(|&b| is_blank(b))
            && self.rows().all(|row| letters(row.record.text) == all)
    }
}
