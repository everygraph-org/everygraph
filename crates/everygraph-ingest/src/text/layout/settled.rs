// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of a text whose table is known: how its identifiers, its numbers and its times are
//! read.

use super::arrow;
use super::grid::Body;
use super::lists;
use super::roles::Roles;
use super::table::{Candidate, Lie, Table};
use super::{Held, Text};
use crate::ids::{Detector, IdColumnType, Key, KeyKind};
use crate::text::header::types_of_ends;
use crate::text::missing::{Codes, is_none};
use crate::text::number::{Numbers, Unclear};
use crate::text::options::{column_name, has_no_name};
use crate::text::output::leading_zero;
use crate::text::parse::{
    CompiledLayout, Counts, EXCERPT, decimal_id, each_field, lines_of, signed, starts_with_zero,
    unsigned,
};
use crate::text::time::{Written, written};
use crate::text::time_format::TimeFormat;
use crate::text::{
    Collector, FirstLine, IdType, IdsRead, Layout, NodeTypes, PartOutput, RowNames, TextError,
    TextOptions, TimeUnit, Times, TypesFrom, widen,
};

/// A text whose table is known.
#[derive(Debug)]
pub(in crate::text) struct Settled {
    pub(in crate::text) layout: Layout,
    /// Why its numbers or its times are not read, where they are not.
    pub(super) fault: Option<TextError>,
    /// Whether another table is left, which the read says ([`Layout::other`]).
    pub(super) has_other: bool,
    /// Where the first line after the header starts in the sample.
    pub(in crate::text) data: usize,
    /// The lines before it, with those of the head.
    pub(in crate::text) lines_before: u64,
    /// Where the first rows end in the sample.
    rows_end: usize,
    /// Of the first rows, those that are valid and those that are not, once they are looked at.
    pub(in crate::text) first_rows: [u64; 2],
    /// Of those that are not valid, the ones with a word for none at an end.
    without_value: u64,
}

impl Settled {
    /// The first rows, those that have the form of the table and those that have not: one without a
    /// value at an end, or with nothing there, has it, and is not valid.
    pub(super) fn check(
        &mut self,
        text: &Text<'_>,
        options: &TextOptions,
        held: &mut Held<'_>,
    ) -> Result<[u64; 2], TextError> {
        let (valid, counts) = self.read_first(text, options, held)?;
        Ok(rows_of(valid, &counts))
    }

    /// [`check`](Self::check), where the first rows are `enough` for a table: here one with nothing at
    /// an end is none of it.
    ///
    /// # Errors
    ///
    /// [`TextError::NotATable`] where they are not.
    pub(super) fn check_that(
        &mut self,
        enough: impl Fn([u64; 2]) -> bool,
        text: &Text<'_>,
        options: &TextOptions,
        held: &mut Held<'_>,
    ) -> Result<[u64; 2], TextError> {
        let (valid, counts) = self.read_first(text, options, held)?;
        if enough(self.with_words()) {
            return Ok(rows_of(valid, &counts));
        }
        let mut found = Collector::<()>::new(self.lines_before, options.max_problems);
        found.push(PartOutput {
            value: None,
            rows: valid,
            counts,
        });
        Err(TextError::NotATable {
            first: Box::new(found.summary),
            layout: self.layout.of_refusal(),
        })
    }

    /// The first rows that are valid or have a word for none at an end, and the others, once they are
    /// looked at.
    pub(super) fn with_words(&self) -> [u64; 2] {
        let [valid, invalid] = self.first_rows;
        [valid + self.without_value, invalid - self.without_value]
    }

    /// Whether some of the first rows have a word for none at an end, and none is valid, but one where the
    /// first line may be a row or not.
    pub(super) fn has_no_value(&self) -> bool {
        let is_either = self.layout.header.is_none() && self.layout.first_line != FirstLine::Sure;
        self.first_rows[0] <= u64::from(is_either) && self.without_value > 0
    }

    /// Whether the first line, which does not say itself that it is a row, is the only one of the first
    /// `rows` that has the form of the table: it may be a title.
    pub(super) fn may_be_title(&self, rows: [u64; 2]) -> bool {
        let is_row = self.layout.header.is_none() && self.layout.first_line != FirstLine::Sure;
        is_row && rows[0] <= 1 && rows[1] > 0
    }

    fn read_first(
        &mut self,
        text: &Text<'_>,
        options: &TextOptions,
        held: &mut Held<'_>,
    ) -> Result<(u64, Counts), TextError> {
        let rows = &text.sample[self.data..self.rows_end];
        let read = self.read_rows(rows, text, options, held)?;
        self.first_rows = [read.0, read.1.invalid];
        self.without_value = read.1.without_value;
        Ok(read)
    }

    /// Reads `rows`, whole lines, as rows of this table. Where nothing says the form of its numbers or
    /// its times, one is valid by its ends.
    fn read_rows(
        &mut self,
        rows: &[u8],
        text: &Text<'_>,
        options: &TextOptions,
        held: &mut Held<'_>,
    ) -> Result<(u64, Counts), TextError> {
        let asked = (self.layout.weight, self.layout.time);
        if self.fault.is_some() {
            (self.layout.weight, self.layout.time) = (None, None);
        }
        let plan = CompiledLayout::new(&self.layout, options, text.tuning);
        (self.layout.weight, self.layout.time) = asked;
        checked(&plan, rows, held)
    }

    /// How many of `lines`, whole ones above the table, have the form of its rows: as many cells, and
    /// both ends, whatever they are.
    pub(super) fn rows_among(
        &mut self,
        lines: &[u8],
        text: &Text<'_>,
        options: &TextOptions,
        held: &mut Held<'_>,
    ) -> Result<u64, TextError> {
        if lines.is_empty() {
            return Ok(0);
        }
        let layout = &mut self.layout;
        let as_text = [IdType::String, IdType::String].map(IdsRead::from);
        let ids = std::mem::replace(&mut layout.ids, as_text);
        let empty = std::mem::take(&mut layout.empty);
        let asked = (layout.weight.take(), layout.time.take());
        let plan = CompiledLayout::new(layout, options, text.tuning);
        (layout.ids, layout.empty) = (ids, empty);
        (layout.weight, layout.time) = asked;
        Ok(checked(&plan, lines, held)?.0)
    }
}

fn checked(
    plan: &CompiledLayout,
    rows: &[u8],
    held: &mut Held<'_>,
) -> Result<(u64, Counts), TextError> {
    let before = held.bytes();
    held.take(plan.checking_bytes(rows))?;
    let read = plan.check(rows);
    held.back_to(before)?;
    Ok(read)
}

/// [`Settled::check`] of so many `valid` rows, and the `counts` of the others.
fn rows_of(valid: u64, counts: &Counts) -> [u64; 2] {
    let without = counts.without_value + counts.empty;
    [valid + without, counts.invalid - without]
}

/// What is known of the first line.
#[derive(Clone, Copy, Debug)]
pub(super) struct First {
    pub(super) is_header: bool,
    pub(super) known: FirstLine,
}

/// The layout of `text` as the table `found`, one of the candidates of `table`.
///
/// # Errors
///
/// The refusal of what the caller asks for, where this table does not have it.
pub(super) fn settle(
    text: &Text<'_>,
    mut table: Table<'_, '_>,
    first: First,
    found: Candidate,
) -> Result<Settled, TextError> {
    let options = table.options;
    let node_types = node_types(text, &table, found.lie, &found.answer.table)?;
    let (empty, row_names) = (empty(&table, &found), row_names(&table, &found));
    let header = table.names.take().map(|names| laid(names, found.lie));
    let roles = found.answer.table;
    let ids = ids_of(
        text,
        &table,
        &roles,
        node_types.is_some(),
        header.as_deref(),
    )?;
    let [source, target] = roles.ends;
    let body = table.body;
    let line = body.rows().next();
    let mut layout = Layout {
        compression: text.head.compression,
        delimiter: super::mark::named(body.grid.mark),
        comments: (text.head).comments(body.grid.mark, line.map(|_| table.columns)),
        direction: text.head.direction,
        first_row: (header.is_none().then_some(line).flatten())
            .map(|row| shown(row.record.text, body.grid.mark)),
        header,
        first_line: first.known,
        skipped: text.head.lines.min(options.skip_lines),
        form: options.form(),
        rules: rules_of(text, body),
        columns: table.columns,
        source,
        target,
        weight: roles.weight,
        numbers: None,
        time: roles.time,
        times: None,
        types: roles.types,
        extra: roles.extra.clone(),
        empty,
        row_names,
        other: None,
        if_first: None,
        arrow: arrow::beside_ends(body, roles.ends).filter(|&(at, _)| !roles.is_used(at)),
        ids,
        ids_asked: options.ids != IdType::Auto,
        codes: roles.ends.map(|at| Codes::of(body.cells(at))),
        node_types,
        may_be_two_types: false,
        on_invalid: options.on_invalid,
        nodes: None,
    };
    layout.may_be_two_types = !options.one_set
        && layout.node_types.is_none()
        && layout.types.is_none()
        && !layout.names_direction()
        && may_share_ids(body, roles.ends, layout.ids[0].read);
    let fault = read_values(text, body, options, &mut layout).err();
    let above = body.first.checked_sub(1).and_then(|at| body.grid.row(at));
    // With those above it that are no record: a rule, and lines of blanks.
    let lines_above = above.map_or(0, |row| widen(row.record.line) + lines_of(row.record.text));
    Ok(Settled {
        layout,
        fault,
        has_other: false,
        data: above.map_or(0, |row| row.record.end),
        lines_before: text.head.lines + lines_above,
        first_rows: [0; 2],
        without_value: 0,
        rows_end: body.rows().last().or(above).map_or(0, |row| row.record.end),
    })
}

/// [`Layout::rules`].
fn rules_of(text: &Text<'_>, body: Body<'_, '_>) -> Option<(u64, u64)> {
    let rules = body.grid.rules;
    // Without a header those above are at the top of the rows.
    let above = if body.first > 0 { rules.above } else { 0 };
    Some((text.line(rules.first?), above))
}

/// The names of the columns, with an empty one where the first line lacks it.
fn laid(mut names: Vec<String>, lie: Lie) -> Vec<String> {
    match lie {
        Lie::Each => {}
        Lie::AfterFirst => names.insert(0, String::new()),
        Lie::BeforeLast => names.push(String::new()),
    }
    names
}

/// The columns without a value that are passed over for that: a row with one there is not valid. Where
/// the names or the caller say the ends, nothing counts on it, but on the mark that ends each row
/// where the names lie over other columns without it.
fn empty(table: &Table<'_, '_>, found: &Candidate) -> Vec<usize> {
    let roles = &found.answer.table;
    let last = roles.ends.into_iter().max().unwrap_or_default();
    let is_empty = |&at: &usize| {
        let is_blank = table.name(found.lie, at).is_some_and(has_no_name);
        is_blank && !roles.is_used(at) && table.column(at).is_empty()
    };
    let before = (0..last).filter(|_| !roles.are_said()).filter(is_empty);
    let is_marked = found.lie == Lie::BeforeLast && !found.is_either;
    let after = is_marked
        .then_some(table.columns - 1)
        .filter(|at| !roles.is_used(*at));
    before.chain(after).collect()
}

/// How the first column names the rows, where it is passed over for that.
fn row_names(table: &Table<'_, '_>, found: &Candidate) -> Option<RowNames> {
    let is_blank = table.name(found.lie, 0).is_some_and(has_no_name);
    let column = is_blank.then(|| table.column(0))?;
    let names_rows = column.counts || found.answer.rows;
    (names_rows && !found.answer.table.is_used(0)).then(|| column.row_names())
}

/// The types of node of the two ends, and who says them; `None` where they are one, or where columns
/// give the type of each node.
fn node_types(
    text: &Text<'_>,
    table: &Table<'_, '_>,
    lie: Lie,
    roles: &Roles,
) -> Result<Option<NodeTypes>, TextError> {
    let options = table.options;
    if roles.types.is_some() {
        return Ok(None);
    }
    let (names, from) = if let Some(given) = &options.node_types {
        let columns = (roles.ends, [roles.weight, roles.time]);
        let names = (0..table.columns).map_while(|at| table.name(lie, at));
        let asked = [options.source.is_some(), options.target.is_some()];
        let names = types_of_ends(given, columns, names, asked).map_err(TextError::CrossedType)?;
        (names, TypesFrom::Caller)
    } else if text.declares_types && !options.one_set {
        (["left", "right"].map(str::to_owned), TypesFrom::Comment)
    } else if let Some(names) = &roles.node_types {
        (names.clone(), TypesFrom::Header)
    } else {
        return Ok(None);
    };
    Ok(Some(NodeTypes { names, from }))
}

/// How the identifiers of the two ends are read. Where they name the same nodes, what is true of
/// one column is of the other; not where they are nodes of two types.
fn ids_of(
    text: &Text<'_>,
    table: &Table<'_, '_>,
    roles: &Roles,
    has_types: bool,
    header: Option<&[String]>,
) -> Result<[IdsRead; 2], TextError> {
    let body = table.body;
    let read = |at: &[usize]| -> Result<IdsRead, TextError> {
        let decimal = match table.options.ids {
            // Text is kept as it is written.
            IdType::String => None,
            _ => decimal_ids(body, at).map_err(|found| TextError::LostDigits {
                column: column_name(header, found.what),
                line: text.line(found.line),
                value: String::from_utf8_lossy(found.value).into_owned(),
            })?,
        };
        let (read, note) = match table.options.ids {
            IdType::Auto => guess_ids(body, at, decimal.is_some()),
            given => (given, None),
        };
        Ok(IdsRead {
            read,
            note,
            decimal,
        })
    };
    if has_types {
        Ok([read(&roles.ends[..1])?, read(&roles.ends[1..])?])
    } else {
        let ids = read(&roles.ends)?;
        Ok([ids.clone(), ids])
    }
}

/// The type of the identifiers of the columns `ids`, those that a program wrote as decimals
/// read as integers where they `are_decimal`, and why it is text when each of them is a decimal
/// integer or some are lists. A field that stands for no value says nothing: its row is invalid.
fn guess_ids(body: Body<'_, '_>, ids: &[usize], are_decimal: bool) -> (IdType, Option<String>) {
    let (mut all_unsigned, mut all_signed, mut all_integers) = (true, true, true);
    let mut zero = None;
    for (_, id) in ids.iter().flat_map(|&at| body.values(at)) {
        if is_none(id) {
            continue;
        }
        let decimal = decimal_id(id).filter(|_| are_decimal);
        let id = decimal.map_or(id, |decimal| &id[..decimal.digits]);
        let (fits_u64, fits_i64) = (unsigned(id, false).is_ok(), signed(id, false).is_ok());
        all_unsigned &= fits_u64;
        all_signed &= fits_i64;
        if starts_with_zero(id) {
            zero.get_or_insert(id);
        } else {
            all_integers &= fits_u64 || fits_i64;
        }
    }
    if all_unsigned {
        return (IdType::Integer, None);
    }
    if all_signed {
        return (IdType::Signed, None);
    }
    let note = match (all_integers, zero) {
        (true, Some(id)) => Some(leading_zero(Some(id))),
        (true, None) => {
            Some("negative and above 2^63 - 1: no 64-bit integer type holds both".to_owned())
        }
        (false, _) => lists::note(body, ids),
    };
    (IdType::String, note)
}

/// Whether two types of node may have identifiers of the columns `ids` in common, read as
/// `read`: integers and names, but no addresses, hashes or UUIDs.
fn may_share_ids(body: Body<'_, '_>, ids: [usize; 2], read: IdType) -> bool {
    match read {
        IdType::Hex => false,
        IdType::String => {
            let mut detector = Detector::new(IdColumnType::Utf8);
            let values = ids.into_iter().flat_map(|at| body.values(at));
            for (_, id) in values.filter(|(_, id)| !is_none(id)) {
                detector.add(Key::Bytes(id));
            }
            detector.kind() == KeyKind::Bytes
        }
        _ => true,
    }
}

/// The first integer that a program wrote as a decimal, `10.0`, when all those of a column
/// of `ids`, the columns of the same nodes, are. What is true of one is of the other: `11.0`
/// is then `11` in both, also where the other has words or fractions.
///
/// # Errors
///
/// The column, and the place and the value of the first of these whose last digits are lost.
fn decimal_ids<'a>(body: Body<'_, 'a>, ids: &[usize]) -> Result<Option<String>, Found<'a, usize>> {
    let values = |at: usize| body.values(at).filter(|(_, id)| !is_none(id));
    let is_decimal = |&at: &usize| {
        values(at).next().is_some() && values(at).all(|(_, id)| decimal_id(id).is_some())
    };
    if !ids.iter().any(is_decimal) {
        return Ok(None);
    }
    let mut first = None;
    for (at, (line, value)) in ids
        .iter()
        .flat_map(|&at| values(at).map(move |found| (at, found)))
    {
        let Some(id) = decimal_id(value) else {
            continue;
        };
        if id.is_lost {
            return Err(Found {
                line,
                value,
                what: at,
            });
        }
        first.get_or_insert(value);
    }
    Ok(first.map(|value| String::from_utf8_lossy(value).into_owned()))
}

/// Settles how the weight and the time are read.
///
/// # Errors
///
/// The first value whose form nothing says.
fn read_values(
    text: &Text<'_>,
    body: Body<'_, '_>,
    options: &TextOptions,
    layout: &mut Layout,
) -> Result<(), TextError> {
    if let Some(at) = layout.weight {
        let values = body.values(at);
        let numbers = Numbers::settle(values.clone().map(|(_, value)| value), options.decimal);
        layout.numbers = Some(numbers.map_err(|number| {
            let mut values = values;
            let line = values.find(|(_, value)| Unclear::of(value).as_ref() == Some(&number));
            TextError::UnclearNumbers {
                column: layout.column_name(at),
                line: line.map_or(0, |(line, _)| text.line(line)),
                number: Box::new(number),
                layout: layout.of_refusal(),
            }
        })?);
    }
    if let Some(at) = layout.time {
        let times = times(body, at, options.time_unit, options.time_format);
        layout.times = Some(times.map_err(|fault| fault.refused(text, at, layout))?);
    }
    Ok(())
}

/// How the column `at` of times is read, by the first of them, when the caller gave their
/// `unit` or their `format`, or did not.
fn times<'a>(
    body: Body<'_, 'a>,
    at: usize,
    unit: Option<TimeUnit>,
    format: Option<TimeFormat>,
) -> Result<Times, TimeFault<'a>> {
    let values = || body.values(at).filter(|(_, value)| !value.is_empty());
    let first = values().find_map(|(_, value)| written(value));
    match (format, unit) {
        (Some(_), Some(_)) => return Err(TimeFault::UnitOfDates),
        (Some(format), None) => return Ok(Times::As(format)),
        (None, Some(_)) if first == Some(Written::Date) => return Err(TimeFault::UnitOfDates),
        (None, Some(unit)) => return Ok(Times::Since1970(unit)),
        (None, None) => {}
    }
    if first == Some(Written::Date) {
        return Ok(Times::Dates);
    }
    let mut fractions = values().filter(|(_, value)| written(value) == Some(Written::Fraction));
    if let Some((line, value)) = fractions.next() {
        return Err(TimeFault::Fraction(Found {
            line,
            value,
            what: (),
        }));
    }
    if let (None, Some((line, value))) = (first, values().next()) {
        let texts: Vec<_> = values().map(|(_, value)| value).collect();
        let formats = TimeFormat::that_read(&texts);
        if !formats.is_empty() {
            return Err(TimeFault::OtherDates(Found {
                line,
                value,
                what: formats,
            }));
        }
    }
    Ok(Times::Numbers)
}

/// A value that says something of its column, and the place of its row's line.
struct Found<'a, T> {
    line: usize,
    value: &'a [u8],
    what: T,
}

/// Why the times of a column cannot be read.
enum TimeFault<'a> {
    /// The first number with a fraction, which needs a unit.
    Fraction(Found<'a, ()>),
    /// They are dates, which take none.
    UnitOfDates,
    /// The first of the dates that are not ISO 8601, and the formats that read them all.
    OtherDates(Found<'a, Vec<TimeFormat>>),
}

impl TimeFault<'_> {
    /// The refusal of the times of the column `at`.
    fn refused(self, text: &Text<'_>, at: usize, layout: &mut Layout) -> TextError {
        let column = layout.column_name(at);
        let shown = |value: &[u8]| String::from_utf8_lossy(value).into_owned();
        match self {
            Self::Fraction(Found { line, value, .. }) => TextError::FractionOfTime {
                column,
                line: text.line(line),
                value: shown(value),
                layout: layout.of_refusal(),
            },
            Self::UnitOfDates => TextError::UnitOfDates { column },
            Self::OtherDates(Found { line, value, what }) => TextError::OtherDates {
                column,
                line: text.line(line),
                value: shown(value),
                formats: (what.into_iter())
                    .filter_map(|format| Some((format, format.read(value)?)))
                    .collect(),
                layout: layout.of_refusal(),
            },
        }
    }
}

/// The start of the row `line` as a line of text shows it: its fields with `, ` between them,
/// up to [`EXCERPT`] bytes of each and of all.
fn shown(line: &[u8], mark: Option<u8>) -> String {
    let mut text = Vec::with_capacity(2 * EXCERPT + 2);
    let mut first = true;
    let _ = each_field(line, mark, |field| {
        if text.len() < EXCERPT {
            text.extend_from_slice(if first { &b""[..] } else { b", " });
            text.extend(field.unescaped(line).take(EXCERPT));
        }
        first = false;
    });
    text.truncate(EXCERPT);
    String::from_utf8_lossy(&text).into_owned()
}

impl Text<'_> {
    /// The line, from 1, of the file that is at `index`, from 0, in the sample.
    pub(super) fn line(&self, index: usize) -> u64 {
        self.head.lines + widen(index) + 1
    }
}
