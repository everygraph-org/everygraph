// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tables that a text may be by another mark or below another line, where it is none as it was
//! asked for, or nothing says which it is.

use super::mark::named;
use super::reading::{Call, Claim, Open, Question, Reading, SHOWN, Tables};
use super::settled::{First, Settled};
use super::tried::{is_table, tried};
use super::{Held, Tell, Text, Verdict, excerpt, settle, settle_mark};
use crate::text::names::first_of;
use crate::text::{ColumnNames, Delimiter, FirstLine, TextError, TextOptions, widen};

/// The tables that a text is by one call.
pub(super) struct Found {
    pub(super) tables: Tables,
    /// The first rows that are valid, and those that are not, by the best of the tables.
    rows: [u64; 2],
    /// Whether it leaves a question open.
    is_open: bool,
    /// Whether the first line names the columns, and how that is known; `None` where it is a part of
    /// a question.
    first: Option<First>,
}

impl Found {
    /// Whether its first line was taken for what it is by a guess.
    fn is_guessed(&self) -> bool {
        self.first
            .is_none_or(|first| first.known == FirstLine::Guessed)
    }
}

/// The tables of `text` with `call`; `None` where it is none so. Each has what `claims` says of the
/// one that is read, or of those of a question.
pub(super) fn tables_of(
    text: &Text<'_>,
    given: &TextOptions,
    call: &Call,
    claims: impl Fn(Option<&Settled>) -> Claim,
    held: &mut Held<'_>,
) -> Result<Option<Found>, TextError> {
    let options = call.on(given);
    let below = text.below(&options);
    let before = held.bytes();
    let found = settle(&below, &options, Tell::Tables, held);
    held.back_to(before)?;
    match found {
        Ok(Verdict::Read(mut then)) => {
            let rows = then.check(&below, &options, held)?;
            let layout = &then.layout;
            let one = Reading {
                call: call.clone(),
                ends: [layout.source, layout.target],
                counts_on: vec![claims(Some(&then))],
            };
            let first = First {
                is_header: layout.header.is_some(),
                known: layout.first_line,
            };
            Ok(is_table(rows).then(|| Found {
                tables: Tables {
                    readings: vec![one],
                    ..Tables::default()
                },
                rows,
                is_open: false,
                first: Some(first),
            }))
        }
        Ok(Verdict::Open(Some(open))) if !open.has_no_table() => {
            let first = open.top.map(|top| First {
                is_header: top.is_header,
                known: top.known,
            });
            let with = |of: Call| of.or(call);
            let mut rows = [0, 0];
            if open.readings.is_empty() {
                // Those that a change of the file makes rows.
                let records = super::records(below.sample, below.complete, None, 3, below.tuning);
                rows[0] = widen(records.len());
            }
            for reading in &open.readings {
                let options = with(reading.call.clone()).on(given);
                if let Some(mut then) = tried(text, &options, held)? {
                    rows = rows.max(then.check(&text.below(&options), &options, held)?);
                }
            }
            let readings = open.readings.into_iter().map(|reading| {
                let of_now = std::iter::once(claims(None));
                Reading {
                    call: with(reading.call),
                    counts_on: of_now.chain(reading.counts_on).collect(),
                    ..reading
                }
            });
            let edits = (open.edits.into_iter()).map(|(edit, call)| (edit, with(call)));
            Ok(Some(Found {
                tables: Tables {
                    readings: readings.collect(),
                    more: open.more,
                    edits: edits.collect(),
                },
                rows,
                is_open: true,
                first,
            }))
        }
        Err(e @ TextError::Budget(_)) => Err(e),
        _ => Ok(None),
    }
}

/// The tables of `text` by `mark`; `None` where it is none.
fn by_mark(
    text: &Text<'_>,
    options: &TextOptions,
    mark: Option<u8>,
    held: &mut Held<'_>,
) -> Result<Option<Found>, TextError> {
    let call = Call {
        delimiter: Some(named(mark)),
        ..Call::default()
    };
    let columns = |then: Option<&Settled>| {
        then.map_or(Claim::Mark(named(mark)), |then| {
            let names = then.layout.header.iter().flatten().map(String::as_str);
            Claim::Columns(first_of(names), then.layout.columns)
        })
    };
    tables_of(text, options, &call, columns, held)
}

/// The tables of a text that one of `marks` separates, and nothing says which: by the mark itself, or
/// below a title that has no column by it. A mark that finds the table further down than another reads
/// a header as a title too, and one that leaves rows that are not valid is of the title and not of
/// the table.
pub(super) fn by_marks(
    text: &Text<'_>,
    options: &TextOptions,
    marks: &[Option<u8>],
    tell: Tell,
    held: &mut Held<'_>,
) -> Result<Option<Box<Open>>, TextError> {
    if tell != Tell::All {
        return Ok(None);
    }
    let (mut whole, mut below) = (Vec::new(), Vec::new());
    for &mark in marks {
        match by_mark(text, options, mark, held)? {
            Some(found) => whole.push((found.rows[1], mark, found.tables)),
            None => below.extend(
                below_title(text, options, (false, Some(mark)), held)?
                    .map(|(lines, found)| (lines, mark, found.tables)),
            ),
        }
    }
    let first = below.iter().map(|(lines, ..)| *lines).min();
    whole.retain(|&(invalid, ..)| invalid == 0 || first.is_none());
    below.retain(|&(lines, ..)| Some(lines) == first);
    let found: Vec<_> = whole.into_iter().chain(below).collect();
    let is_found = |mark: &Option<u8>| found.iter().any(|(_, by, _)| by == mark);
    let mut its: Vec<Delimiter> = marks.iter().copied().filter(is_found).map(named).collect();
    if its.is_empty() {
        // One by which the table cannot be read is not named, but where none is.
        its = marks.iter().copied().map(named).collect();
    }
    let tables = found.into_iter().map(|(_, _, tables)| tables).collect();
    Ok(Some(of_question(Question::Separator(its), tables)))
}

/// The tables of `text` by the first of `marks` that gives one.
pub(super) fn by_one_of(
    marks: &[u8],
    text: &Text<'_>,
    options: &TextOptions,
    held: &mut Held<'_>,
) -> Result<Option<Tables>, TextError> {
    for &mark in marks {
        let found = by_mark(text, options, Some(mark), held)?;
        if let Some(found) = found.filter(|found| !found.tables.readings.is_empty()) {
            return Ok(Some(found.tables));
        }
    }
    Ok(None)
}

/// The refusal of a text whose record at `at` has what separates its columns in brackets. Blanks may
/// separate them.
pub(super) fn in_brackets(
    text: &Text<'_>,
    options: &TextOptions,
    at: usize,
    or_blanks: bool,
    held: &mut Held<'_>,
) -> Result<TextError, TextError> {
    let records = super::records(text.sample, text.complete, None, at + 1, text.tuning);
    let (line, row) = records.last().map_or((0, String::new()), |record| {
        (record.line, excerpt(record.text))
    });
    let readings = match or_blanks {
        true => {
            by_mark(text, options, None, held)?.map_or_else(Vec::new, |found| found.tables.readings)
        }
        false => Vec::new(),
    };
    Ok(TextError::InBrackets {
        line: text.line(line),
        row,
        readings,
    })
}

/// The tables of each, and one of those that have the same call.
impl FromIterator<Tables> for Tables {
    fn from_iter<T: IntoIterator<Item = Self>>(all: T) -> Self {
        all.into_iter().fold(Self::default(), |mut all, one| {
            for reading in one.readings {
                let is_there = all.readings.iter().any(|other| other.call == reading.call);
                all.readings.extend((!is_there).then_some(reading));
            }
            all.more += one.more;
            all.edits.extend(one.edits);
            all
        })
    }
}

fn of_question(question: Question, tables: Tables) -> Box<Open> {
    let Tables {
        mut readings,
        more,
        edits,
    } = tables;
    let more = more + readings.len().saturating_sub(SHOWN);
    readings.truncate(SHOWN);
    Box::new(Open {
        question,
        readings,
        more,
        edits,
        names: ColumnNames::default(),
        top: None,
    })
}

/// The tables of a text whose first line is a `title`, or is the header or an edge all the same.
pub(super) fn past_title(
    text: &Text<'_>,
    options: &TextOptions,
    title: Question,
    tell: Tell,
    held: &mut Held<'_>,
) -> Result<Option<Box<Open>>, TextError> {
    let Question::Title { line, .. } = title else {
        return Ok(None);
    };
    if tell != Tell::All {
        return Ok(None);
    }
    let below = from_line(text, options, line - 1, held)?;
    let first = text.line(0);
    let with = |is_header| Call {
        header: Some(is_header),
        ..Call::default()
    };
    let is_header = |_: Option<&Settled>| Claim::IsHeader(first);
    let mut names = tables_of(text, options, &with(true), is_header, held)?;
    if names.is_none()
        && let Some([source, target]) = options.node_types.clone()
    {
        // The names that it has then may be those of the types in the other order.
        let call = Call {
            node_types: Some([target, source]),
            ..with(true)
        };
        names = tables_of(text, options, &call, is_header, held)?;
    }
    // Where every row is valid below the title, one that is not says that no name is above it.
    if below.iter().any(|found| found.rows[1] == 0) {
        names = names.filter(|found| found.rows[1] == 0);
    }
    let edge = tables_of(text, options, &with(false), |_| Claim::IsEdge(first), held)?;
    let edge = edge.filter(|found| found.rows[1] == 0);
    let tables = below.into_iter().chain(names).chain(edge);
    let tables = tables.map(|found| found.tables).collect();
    Ok(Some(of_question(title, tables)))
}

/// The tables below the first `lines`: one where what is there says whether its first line names the
/// columns, else those with this line as their header, and those with it as an edge.
fn from_line(
    text: &Text<'_>,
    options: &TextOptions,
    lines: u64,
    held: &mut Held<'_>,
) -> Result<Vec<Found>, TextError> {
    let by = |header| Call {
        skip_lines: Some(lines),
        header,
        ..Call::default()
    };
    let line = lines + 1;
    let found = tables_of(text, options, &by(None), |_| Claim::StartsAt(line), held)?;
    if let Some(found) = found.filter(|found| !found.is_guessed()) {
        return Ok(vec![found]);
    }
    let mut both = Vec::new();
    for (is_header, claim) in [(true, Claim::IsHeader(line)), (false, Claim::IsEdge(line))] {
        let call = by(Some(is_header));
        both.extend(tables_of(text, options, &call, |_| claim.clone(), held)?);
    }
    Ok(both)
}

/// Whether the rows were read `to_the_end`, and the mark of the table, where it is known.
type Below = (bool, Option<Option<u8>>);

/// The tables below the title above them, and the lines of the title. Rows of figures under a line of
/// words are a table where the file was read to its end: lines that are only not valid are no title.
/// Rows without a header are one where all are valid: by a mark below the first line alone, else
/// where the first of them has figures and no word.
fn below_title(
    text: &Text<'_>,
    options: &TextOptions,
    (to_the_end, mark): Below,
    held: &mut Held<'_>,
) -> Result<Option<(u64, Found)>, TextError> {
    const TITLE: usize = 40;
    let by = |lines, delimiter| Call {
        skip_lines: Some(lines),
        delimiter,
        ..Call::default()
    };
    let mut next = text.head.lines + 1;
    for _ in 0..TITLE {
        // The empty lines between the title and the table are of the title.
        let below = text.below(&by(next, None).on(options));
        if below.sample.is_empty() {
            break;
        }
        let lines = match below.head.has_comments() {
            true => next,
            false => below.head.lines,
        };
        next = lines + 1;
        let starts = |_: Option<&Settled>| Claim::StartsAt(lines + 1);
        let of =
            |mark, held: &mut Held<'_>| tables_of(text, options, &by(lines, mark), starts, held);
        let Some(found) = of(mark.map(named), held)? else {
            continue;
        };
        let has_header = (found.first)
            .is_some_and(|first| first.is_header && !(to_the_end && found.is_guessed()));
        // Rows without a header: by a mark, or because figures are no names.
        let has_rows = found.rows[1] == 0
            && text.starts_with_words()
            && match mark {
                Some(_) => lines == text.head.lines + 1,
                None => !found.is_guessed(),
            };
        // The last two lines of a text that is no table may leave the same question open.
        if !has_header && !has_rows || found.is_open && found.rows[0] == 1 {
            continue;
        }
        // Below the title the mark may be clear without its option.
        let is_clear = match mark {
            None => false,
            Some(mark) => matches!(settle_mark(&below, options, held)?, Ok(of) if of == mark),
        };
        let found = match is_clear {
            true => of(None, held)?.unwrap_or(found),
            false => found,
        };
        return Ok(Some((lines, found)));
    }
    Ok(None)
}

/// Why other tables of a text are looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// Its columns are not those that are asked for, or its first rows are of no table.
    First,
    /// Rows are not valid, and all were read.
    Rows,
    /// The same, and no row is valid: the first line may be a title.
    EveryRow,
    /// A row has a value in a column that has none in the first rows.
    LateValue,
}

/// The other tables that a text may be which `failed` as it was asked for. None where its first rows
/// are of a table, but where one has a late value.
pub(in crate::text) fn others(
    text: &Text<'_>,
    options: &TextOptions,
    failed: Failed,
    held: &mut Held<'_>,
) -> Result<Tables, TextError> {
    if failed == Failed::LateValue {
        let late = Text {
            has_late_value: true,
            ..text.clone()
        };
        let found = settle(&late, options, Tell::All, held);
        return Ok(match found {
            Ok(Verdict::Open(Some(open))) => Tables {
                readings: open.readings,
                more: open.more,
                edits: open.edits,
            },
            _ => Tables::default(),
        });
    }
    let below_first = |held: &mut Held<'_>| -> Result<Option<Tables>, TextError> {
        let found = from_line(text, options, text.head.lines + 1, held)?;
        let is_table = |found: &Found| {
            let has_header = found.first.is_some_and(|first| first.is_header);
            found.rows[1] == 0 && (has_header || text.starts_with_words())
        };
        let whole = found.into_iter().filter(is_table);
        let mut tables = whole.map(|found| found.tables).peekable();
        Ok(tables.peek().is_some().then(|| tables.collect()))
    };
    if failed == Failed::EveryRow
        && let Some(found) = below_first(held)?
    {
        return Ok(found);
    }
    let before = held.bytes();
    let now = settle(text, options, Tell::All, held);
    held.back_to(before)?;
    if let Ok(Verdict::Read(mut then)) = now {
        if is_table(then.check(text, options, held)?) {
            return Ok(Tables::default());
        }
        // The other table of its names.
        if let Some(other) = then.layout.other.take() {
            let options = other.call.on(options);
            if let Some(mut then) = tried(text, &options, held)?
                && then.check(&text.below(&options), &options, held)?[1] == 0
            {
                return Ok(Tables {
                    readings: vec![*other],
                    ..Tables::default()
                });
            }
        }
    }
    let titled = below_title(text, options, (failed != Failed::First, None), held)?;
    let titled = titled.map(|(_, found)| found);
    if titled.as_ref().is_some_and(|found| !found.is_guessed()) {
        return Ok(titled.map(|found| found.tables).unwrap_or_default());
    }
    if let Some(found) = by_one_of(b":^~;,|\t", text, options, held)? {
        return Ok(found);
    }
    let found = match failed {
        Failed::First => below_first(held)?,
        _ => None,
    };
    Ok(found
        .or(titled.map(|found| found.tables))
        .unwrap_or_default())
}
