// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tables that a text may be by another mark or below another line, where it is none as it was
//! asked for, or nothing says which it is.

use std::collections::BTreeSet;

use super::mark::named;
use super::reading::{Call, Claim, Open, Question, SHOWN, Tables, Top};
use super::settled::{First, Settled};
use super::tried::{Offer, is_table, offer, offered};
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
    /// The lines, after the first, that it passes over and that have the form of a row.
    passed: u64,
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

    /// These tables and those of `other`, which has the same first line.
    fn and(self, other: Self) -> Self {
        let tables: Tables = [self.tables, other.tables].into_iter().collect();
        Self {
            tables: tables.shown(),
            rows: self.rows.max(other.rows),
            is_open: self.is_open || other.is_open,
            passed: self.passed.max(other.passed),
            first: self.first,
        }
    }
}

/// The most calls that are tried for the names that two columns have: each name in one more option
/// asks for up to three times as many.
const TRIED: usize = 32;

/// The tables of `text` with `call`; `None` where it is none so. Each has what `claims` says of the
/// one that is read, or of those of a question. Where two columns have the name that one is looked for
/// by, there is a table for the position of each, until there are as many as a refusal shows.
pub(super) fn tables_of(
    text: &Text<'_>,
    given: &TextOptions,
    call: &Call,
    claims: &dyn Fn(Option<&Settled>) -> Claim,
    held: &mut Held<'_>,
) -> Result<Option<Found>, TextError> {
    let mut all: Option<Found> = None;
    // The last one is the next, with the columns of such a name that it asks for.
    let mut calls = vec![(call.clone(), BTreeSet::new())];
    for _ in 0..TRIED {
        let is_full = |all: &Found| all.tables.readings.len() >= SHOWN;
        let next = calls.pop().filter(|_| !all.as_ref().is_some_and(is_full));
        let Some((call, columns)) = next else {
            break;
        };
        match by_call(text, given, &call, claims, held) {
            Ok(None) => {}
            Ok(Some(mut found)) => {
                let says = |(column, which, name): &(usize, usize, String)| Claim::OneOfName {
                    column: *column,
                    which: *which,
                    name: name.clone(),
                };
                for reading in &mut found.tables.readings {
                    reading.counts_on.extend(columns.iter().map(says));
                }
                all = Some(match all {
                    Some(all) => all.and(found),
                    None => found,
                });
            }
            Err(TextError::NameTwice(twice)) => {
                for (which, &position) in twice.positions.iter().enumerate().rev() {
                    let option = twice.option_at(position);
                    let call = option.and_then(|option| call.asking(given, option, position));
                    // One column is not both ends, whatever the other options ask for.
                    let is_loop = |call: &Call| {
                        let options = call.on(given);
                        options.source.is_some() && options.source == options.target
                    };
                    if let Some(call) = call.filter(|call| !is_loop(call)) {
                        let mut columns = columns.clone();
                        columns.insert((position - 1, which, twice.name.clone()));
                        calls.push((call, columns));
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(all)
}

/// [`tables_of`] by the `call` alone.
///
/// # Errors
///
/// [`TextError::NameTwice`] where two columns have the name of one that is looked for.
fn by_call(
    text: &Text<'_>,
    given: &TextOptions,
    call: &Call,
    claims: &dyn Fn(Option<&Settled>) -> Claim,
    held: &mut Held<'_>,
) -> Result<Option<Found>, TextError> {
    let options = call.on(given);
    let below = text.below(&options);
    let before = held.bytes();
    let found = settle(&below, &options, Tell::Tables, held);
    held.back_to(before)?;
    match found {
        Ok(Verdict::Read(then)) => {
            // A line that is drawn starts no table that is below a title.
            let rule = then.layout.rules.map(|(line, _)| line);
            if call.skip_lines.is_some() && rule == Some(below.head.lines + 1) {
                return Ok(None);
            }
            let found = offer(text, given, call.clone(), *then, held)?;
            Ok(found.filter(|found| is_table(found.rows)).map(|found| {
                let layout = &found.then.layout;
                let first = First {
                    is_header: layout.header.is_some(),
                    known: layout.first_line,
                };
                let claim = claims(Some(&found.then));
                Found {
                    tables: Tables {
                        readings: vec![found.reading(under_title(&found, vec![claim]))],
                        ..Tables::default()
                    },
                    rows: found.rows,
                    is_open: false,
                    passed: found.passed[1],
                    first: Some(first),
                }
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
            // The options may have the names of a first line that is a header by a guess.
            let is_guess = |top: &Top| top.is_header && top.known == FirstLine::Guessed;
            let is_header = open
                .top
                .filter(is_guess)
                .map(|top| Claim::IsHeader(top.line));
            let of_text = match (claims(None), is_header) {
                (Claim::StartsAt(_) | Claim::IsHeader(_), Some(is_header)) => vec![is_header],
                (claim, is_header) => [claim].into_iter().chain(is_header).collect(),
            };
            let (mut readings, mut passed) = (Vec::new(), 0);
            for reading in open.readings {
                let found = offered(text, given, with(reading.call), held)?;
                if let Some(found) = found.filter(|found| is_table(found.rows)) {
                    rows = rows.max(found.rows);
                    passed = passed.max(found.passed[1]);
                    let claims = of_text.iter().cloned().chain(reading.counts_on);
                    readings.push(found.reading(under_title(&found, claims.collect())));
                }
            }
            let edits = (open.edits.into_iter()).map(|(edit, call)| (edit, with(call)));
            let tables = Tables {
                readings,
                more: open.more,
                edits: edits.collect(),
            };
            let has_one = !tables.readings.is_empty() || !tables.edits.is_empty();
            Ok(has_one.then_some(Found {
                tables,
                rows,
                is_open: true,
                passed,
                first,
            }))
        }
        Err(e @ (TextError::Budget(_) | TextError::NameTwice(_))) => Err(e),
        _ => Ok(None),
    }
}

/// The `claims` of a table, and where a line that `found` passes over has the form of a row, that it is a
/// title.
fn under_title(found: &Offer, mut claims: Vec<Claim>) -> Vec<Claim> {
    if let Some(lines) = found.call.skip_lines
        && found.passed != [0; 2]
    {
        claims.retain(|claim| !matches!(claim, Claim::StartsAt(_)));
        claims.insert(0, Claim::TitleAbove(lines + 1));
    }
    claims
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
    tables_of(text, options, &call, &columns, held)
}

/// The tables of a text that one of `marks` separates, and nothing says which: by the mark itself, or
/// below a title that has no column by it. A mark that finds the table further down than another reads
/// a header as a title too, and one that leaves out as many rows as the title has lines is of the title
/// and not of the table.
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
                below_title(text, options, Some(mark), held)?
                    .map(|below| (below.lines, mark, below.tables)),
            ),
        }
    }
    let first = below.iter().map(|(lines, ..)| *lines).min();
    whole.retain(|&(invalid, ..)| first.is_none_or(|lines| invalid < lines));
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
    let by_blanks = match or_blanks {
        true => by_mark(text, options, None, held)?,
        false => None,
    };
    let mut readings = by_blanks.map_or_else(Vec::new, |found| found.tables.readings);
    for reading in &mut readings {
        // The mark is the question, and not how many columns it gives.
        let is_other = |claim: &Claim| !matches!(claim, Claim::Mark(_) | Claim::Columns(..));
        reading.counts_on.retain(is_other);
        let mark = Claim::Mark(Delimiter::Whitespace);
        reading.counts_on.insert(0, mark);
    }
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
        readings,
        more,
        edits,
    } = tables.shown();
    Box::new(Open {
        question,
        readings,
        more,
        edits,
        names: ColumnNames::default(),
        top: None,
    })
}

/// The tables of a text whose `first` line is a `title`, or is the header or an edge all the same.
pub(super) fn past_title(
    text: &Text<'_>,
    options: &TextOptions,
    (first, title): (u64, Question),
    tell: Tell,
    held: &mut Held<'_>,
) -> Result<Option<Box<Open>>, TextError> {
    let Question::Title { line, .. } = title else {
        return Ok(None);
    };
    if tell != Tell::All {
        return Ok(None);
    }
    let below = from_line(text, options, (line - 1, None), held)?;
    let with = |is_header| Call {
        header: Some(is_header),
        ..Call::default()
    };
    let is_header = |_: Option<&Settled>| Claim::IsHeader(first);
    let mut names = tables_of(text, options, &with(true), &is_header, held)?;
    if names.is_none()
        && let Some([source, target]) = options.node_types.clone()
    {
        // The names that it has then may be those of the types in the other order.
        let call = Call {
            node_types: Some([target, source]),
            ..with(true)
        };
        names = tables_of(text, options, &call, &is_header, held)?;
    }
    // Where every row is valid below the title, one that is not says that no name is above it.
    if below.iter().any(|found| found.rows[1] == 0) {
        names = names.filter(|found| found.rows[1] == 0);
    }
    let edge = tables_of(text, options, &with(false), &|_| Claim::IsEdge(first), held)?;
    let edge = edge.filter(|found| found.rows[1] == 0);
    let tables = below.into_iter().chain(names).chain(edge);
    let tables = tables.map(|found| found.tables).collect();
    Ok(Some(of_question(title, tables)))
}

/// The tables below the first `lines`, by the `delimiter` where it must be asked for: one where what is
/// there says whether its first line names the columns, else those with this line as their header, and
/// those with it as an edge.
fn from_line(
    text: &Text<'_>,
    options: &TextOptions,
    (lines, delimiter): (u64, Option<Delimiter>),
    held: &mut Held<'_>,
) -> Result<Vec<Found>, TextError> {
    let by = |header| Call {
        skip_lines: Some(lines),
        delimiter,
        header,
        ..Call::default()
    };
    let line = lines + 1;
    let found = tables_of(text, options, &by(None), &|_| Claim::StartsAt(line), held)?;
    if let Some(found) = found.filter(|found| !found.is_guessed()) {
        return Ok(vec![found]);
    }
    let mut both = Vec::new();
    for (is_header, claim) in [(true, Claim::IsHeader(line)), (false, Claim::IsEdge(line))] {
        let call = by(Some(is_header));
        both.extend(tables_of(text, options, &call, &|_| claim.clone(), held)?);
    }
    Ok(both)
}

/// The tables below the lines of a title.
struct BelowTitle {
    /// These lines, with the head.
    lines: u64,
    tables: Tables,
    /// Whether nothing says that its first line names the columns, or is an edge: there is a table for
    /// each.
    is_guessed: bool,
}

/// The tables below a title, by `mark` where it is known. Each of the first lines, whatever it looks
/// like, may be the first of a table, where those below have its form: the first is the one that leaves
/// out the fewest rows, and the next one is given too where it may be a title as well.
fn below_title(
    text: &Text<'_>,
    options: &TextOptions,
    mark: Option<Option<u8>>,
    held: &mut Held<'_>,
) -> Result<Option<BelowTitle>, TextError> {
    const TITLE: usize = 40;
    let by = |lines, delimiter| Call {
        skip_lines: Some(lines),
        delimiter,
        ..Call::default()
    };
    let mut next = text.head.lines + 1;
    let mut starts = Vec::new();
    for at in 0..TITLE {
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
        let call = by(lines, mark.map(named));
        let claim = |_: Option<&Settled>| Claim::StartsAt(lines + 1);
        let found = tables_of(text, options, &call, &claim, held)?;
        // The last lines of a text that is no table may leave the same question open, and the last one
        // has its own form.
        let is_last = |found: &Found| {
            let has_names = |first: First| first.is_header && first.known == FirstLine::Sure;
            found.rows[0] == 1 && (found.is_open || at > 0 && !found.first.is_some_and(has_names))
        };
        let Some(found) = found.filter(|found| !is_last(found)) else {
            continue;
        };
        starts.push((found.rows[1] + found.passed, found.is_guessed(), lines));
        if !found.is_guessed() {
            break;
        }
    }
    starts.sort_unstable();
    let Some(&(_, is_guessed, lines)) = starts.first() else {
        return Ok(None);
    };
    let mut tables = Vec::new();
    for &(.., lines) in starts.iter().take(1 + usize::from(is_guessed)) {
        // Below the title the mark may be clear without its option.
        let is_clear = match mark {
            None => true,
            Some(mark) => {
                let below = text.below(&by(lines, None).on(options));
                matches!(settle_mark(&below, options, held)?, Ok(of) if of == mark)
            }
        };
        let delimiter = mark.filter(|_| !is_clear).map(named);
        let found = from_line(text, options, (lines, delimiter), held)?;
        tables.extend(found.into_iter().map(|found| found.tables));
    }
    Ok(Some(BelowTitle {
        lines,
        tables: tables.into_iter().collect(),
        is_guessed,
    }))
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
    let before = held.bytes();
    let now = settle(text, options, Tell::All, held);
    held.back_to(before)?;
    let mut has_no_row = failed == Failed::EveryRow;
    if let Ok(Verdict::Read(mut then)) = now {
        let rows = then.check(text, options, held)?;
        if is_table(rows) {
            return Ok(Tables::default());
        }
        has_no_row |= then.may_be_title(rows);
        // The other table of its names.
        if let Some(other) = then.layout.other.take()
            && let Some(found) = offered(text, options, other.call.clone(), held)?
            && found.rows[1] == 0
        {
            return Ok(Tables {
                readings: vec![*other],
                ..Tables::default()
            });
        }
    }
    let titled = below_title(text, options, None, held)?;
    let (titled, guessed) = match titled {
        Some(titled) if titled.is_guessed && !has_no_row => (None, titled.tables),
        titled => (titled.map(|titled| titled.tables), Tables::default()),
    };
    if let Some(titled) = titled {
        return Ok(titled);
    }
    let by_mark = by_one_of(b":^~;,|\t", text, options, held)?;
    Ok(by_mark.unwrap_or(guessed))
}

#[cfg(test)]
mod tests {
    use everygraph_core::{Memory, MemorySource};

    use super::{Failed, Held, TextOptions, others};
    use crate::text::tuning::TUNING;
    use crate::text::{Start, Tables};

    /// The tables below a title whose columns, all of the name `a`, have the `cell` of each column in
    /// two rows, where the first `asked` options ask for `a`; and how often something is reserved for
    /// them, which each call that is tried does.
    fn of_one_name(cell: fn(u32) -> String, asked: usize) -> (Tables, u32) {
        let row: Vec<String> = (1..=8).map(cell).collect();
        let row = row.join(",");
        let text = format!("Report\na,a,a,a,a,a,a,a\n{row}\n{row}\n");
        let asks = |at: usize| (at < asked).then(|| "a".to_owned());
        let options = TextOptions {
            source: asks(0),
            target: asks(1),
            weight: asks(2),
            time: asks(3),
            types: asks(4).map(|of| [of.clone(), asks(5).unwrap_or("8".to_owned())]),
            ..TextOptions::default()
        };
        let source = MemorySource::new(text.as_bytes());
        let start = Start::read(&source, &options, TUNING, &Memory::unlimited(), Some(false));
        let mut count = 0;
        let mut reserve = |_| {
            count += 1;
            Ok(())
        };
        let mut held = Held::new(&mut reserve, 4096);
        let start = start.unwrap();
        let tables = others(&start.text(&TUNING), &options, Failed::First, &mut held).unwrap();
        (tables, count)
    }

    /// Six options that ask for a name of three columns have 3^6 calls. The search ends with the tables
    /// that are shown, and where there are none it does not grow with the options.
    #[test]
    fn a_name_in_many_options_is_looked_for_in_a_few_calls() {
        for asked in 2..=6 {
            let (tables, _) = of_one_name(|at| at.to_string(), asked);
            assert_eq!((tables.readings.len(), tables.more), (4, 0), "{asked}");
        }
        let [few, many] = [3, 6].map(|asked| {
            // No weight is a word.
            let (tables, count) = of_one_name(|at| format!("n{at}"), asked);
            assert_eq!(tables, Tables::default(), "{asked}");
            count
        });
        assert!(0 < few && many <= 2 * few, "{few} and {many}");
    }
}
