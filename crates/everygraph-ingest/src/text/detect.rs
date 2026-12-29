// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of a text, from its first lines after its head.

use std::cmp::Ordering;

use super::format::Format;
use super::head::{DELIMITERS, Head, count};
use super::header::{first_line, has_names, source_and_target, under_title};
use super::number::{Numbers, Unclear};
use super::options::{column_at, column_name, position};
use super::output::leading_zero;
use super::parse::{
    EXCERPT, Field, decimal_id, each_field, is_digits, is_empty, lines_of, signed,
    starts_with_zero, unsigned,
};
use super::records::{End, Records};
use super::time::{Written, written};
use super::time_format::TimeFormat;
use super::tuning::Tuning;
use super::{
    Delimiter, FirstLine, Header, IdType, Layout, TextError, TextOptions, TimeUnit, Times, widen,
};
use crate::ids::{Detector, IdColumnType, Key, KeyKind};

/// Rows looked at for the layout, and to see whether the text is a table of edges.
const ROWS: usize = 100;

pub(super) struct Detected {
    pub(super) layout: Layout,
    /// Where the first line after the header starts in the sample.
    pub(super) data: usize,
    /// The lines before it, with those of the head.
    pub(super) lines_before: u64,
    /// Where the first [`ROWS`] rows end in the sample.
    pub(super) rows_end: usize,
}

/// A record of the sample that is not empty.
#[derive(Clone, Copy, Debug)]
struct Line<'a> {
    /// The place, from 0, of the line it starts in.
    index: usize,
    text: &'a [u8],
    /// Where the next record starts.
    end: usize,
}

/// The first `most` records of `sample`, the start of a text, that are there whole and not
/// empty, the fields separated by `delimiter`. `complete` when it is all of the text.
fn records_of<'a>(
    sample: &'a [u8],
    complete: bool,
    delimiter: Option<u8>,
    most: usize,
    tuning: &Tuning,
) -> Vec<Line<'a>> {
    let records = Records::new(delimiter, tuning);
    let mut lines = Vec::with_capacity(most);
    let (mut at, mut index) = (0, 0);
    while at < sample.len() && lines.len() < most {
        let End::At(len) = records.end(&sample[at..], complete) else {
            break;
        };
        let record = &sample[at..at + len];
        at += len;
        let text = record.strip_suffix(b"\n").unwrap_or(record);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        if !is_empty(text, None) {
            lines.push(Line {
                index,
                text,
                end: at,
            });
        }
        index += record.iter().filter(|&&b| b == b'\n').count();
    }
    lines
}

/// The separators that a text may have when `asked` is asked for.
fn separators(asked: Delimiter) -> impl Iterator<Item = Option<u8>> + Clone {
    DELIMITERS
        .into_iter()
        .filter(move |_| asked == Delimiter::Auto)
        .chain(match asked {
            Delimiter::Auto => None,
            Delimiter::Whitespace => Some(None),
            Delimiter::Byte(d) => Some(Some(d)),
        })
}

/// Whether `sample`, the start of a longer text after its head, holds two whole records: a
/// header and a row, or two rows.
pub(super) fn holds_a_row(sample: &[u8], delimiter: Delimiter, tuning: &Tuning) -> bool {
    separators(delimiter).all(|d| records_of(sample, false, d, 2, tuning).len() == 2)
}

/// Settles the layout from `sample`, the first bytes of the text after its `head`
/// (`complete` if it is all of it). With `two_kinds` the file declares two kinds of node.
/// The names of a header are made once `hold` has taken the most bytes they hold.
pub(super) fn detect(
    sample: &[u8],
    complete: bool,
    two_kinds: bool,
    head: Head,
    options: &TextOptions,
    tuning: &Tuning,
    hold: &mut dyn FnMut(u64) -> Result<(), TextError>,
) -> Result<Detected, TextError> {
    if head.carriage_returns {
        return Err(TextError::Format(Format::CarriageReturns, head.compression));
    }
    if sample.is_empty() {
        return Err(TextError::Empty(head.comments(None, None)));
    }
    if !sample.contains(&b'\n') && has_carriage_return(sample) {
        return Err(TextError::Format(Format::CarriageReturns, head.compression));
    }
    // Every line may have this many fields.
    let (named, _) = asked_for(options, usize::MAX);
    let (delimiter, lines) = settle_delimiter(
        separators(head.delimiter),
        |delimiter| records_of(sample, complete, delimiter, ROWS + 1, tuning),
        |line, delimiter| has_names(line, delimiter, &named),
    )
    .map_err(TextError::UnclearSeparator)?;
    if lines.is_empty() && !complete {
        return Err(TextError::FirstLineTooLong {
            line: head.lines + 1,
            limit: sample.len() - 1,
        });
    }
    let first_columns = lines.first().and_then(|line| count(line.text, delimiter));
    let (named, first_ends) = asked_for(options, first_columns.unwrap_or(usize::MAX));
    let texts = lines.iter().map(|line| line.text);
    let (has_header, first_line) = match options.header {
        _ if lines.is_empty() => (false, FirstLine::Asked),
        Header::Present => (true, FirstLine::Asked),
        Header::Absent => (false, FirstLine::Asked),
        // KONECT, whose files declare two kinds, writes no header.
        Header::Auto if two_kinds => (false, FirstLine::Sure),
        Header::Auto => {
            let only = complete && lines.len() == 1;
            first_line(texts.clone(), delimiter, only, &named, first_ends)
        }
    };
    if first_line != FirstLine::Asked
        && let Some((named, at)) = under_title(texts, delimiter, first_ends)
    {
        return Err(TextError::Title {
            named,
            columns: first_columns.unwrap_or(named),
            line: head.lines + widen(lines[at].index) + 1,
        });
    }
    let header = has_header
        .then(|| names(lines[0].text, delimiter, hold))
        .transpose()?;
    let end = (ROWS + usize::from(has_header)).min(lines.len());
    let rows = Rows {
        lines: &lines[usize::from(has_header)..end],
        delimiter,
    };
    // The first row that is not malformed says how many fields every row has.
    let columns = match &header {
        Some(names) => names.len(),
        None => (rows
            .lines
            .iter()
            .find_map(|line| count(line.text, delimiter)))
        .unwrap_or(2),
    };

    let resolve = |asked: &String| resolve(asked, header.as_deref(), columns);
    let optional = |asked: &Option<String>| asked.as_ref().map(resolve).transpose();
    let asked = [optional(&options.source)?, optional(&options.target)?];
    let (weight, time) = (optional(&options.weight)?, optional(&options.time)?);
    let kind = optional(&options.kind)?;
    let extra = (options.extra.iter().map(resolve)).collect::<Result<Vec<_>, _>>()?;
    let ids_at = source_and_target(
        asked,
        |at| [weight, time, kind].contains(&Some(at)) || extra.contains(&at),
        header.iter().flatten().map(String::as_str),
    );
    if let Some(at) = ids_at.into_iter().find(|&at| at >= columns) {
        return Err(match columns {
            0 | 1 => TextError::BeyondColumns {
                position: at + 1,
                columns,
            },
            _ => TextError::NoColumnLeft(columns),
        });
    }
    if ids_at[0] == ids_at[1] {
        return Err(TextError::SameColumn(column_name(
            header.as_deref(),
            ids_at[0],
        )));
    }
    let digits = if two_kinds {
        let column = rows.column_of_digits(ids_at);
        Some(column.ok_or(TextError::Format(Format::TwoKinds, head.compression))?)
    } else {
        None
    };
    let decimal_id = match options.ids {
        // Text is kept as it is written.
        IdType::String => None,
        _ if two_kinds => None,
        _ => rows.decimal_ids(ids_at).map_err(|found| {
            let of_none = |at| column_name(header.as_deref(), at);
            TextError::LostDigits {
                column: of_none(found.what),
                line: head.lines + widen(found.line) + 1,
                value: String::from_utf8_lossy(found.value).into_owned(),
            }
        })?,
    };
    let (ids, ids_note) = match options.ids {
        IdType::Auto => match rows.guess_ids(ids_at, decimal_id.is_some()) {
            // `-` is a prefix here: `-0` and `0` are two nodes.
            (IdType::Signed, _) if digits.is_some() => {
                let note = "the file declares two kinds of node";
                (IdType::String, Some(note.to_owned()))
            }
            guessed => guessed,
        },
        given => (given, None),
    };
    let head_lines = head.lines;
    let skipped = head_lines.min(options.skip_lines);
    let direction = head.direction;
    let mut layout = Layout {
        compression: head.compression,
        delimiter: delimiter.map_or(Delimiter::Whitespace, Delimiter::Byte),
        comments: head.comments(delimiter, (!rows.lines.is_empty()).then_some(columns)),
        direction,
        first_row: (header.is_none().then_some(rows.lines.first()).flatten())
            .map(|line| shown(line.text, delimiter)),
        header,
        first_line,
        skipped,
        form: options.form(),
        columns,
        source: ids_at[0],
        target: ids_at[1],
        weight,
        numbers: None,
        time,
        times: None,
        kind,
        extra,
        ids,
        ids_asked: options.ids != IdType::Auto,
        ids_note,
        decimal_id,
        one_set: false,
        digits,
        on_invalid: options.on_invalid,
        nodes: None,
    };
    layout.one_set =
        !layout.names_direction() && digits.is_none() && rows.may_share_ids(ids_at, ids);
    let line_of = |index: usize| head_lines + widen(index) + 1;
    let text = |value: &[u8]| String::from_utf8_lossy(value).into_owned();
    if let Some(at) = weight {
        let values = rows.column(at);
        let numbers = Numbers::settle(values.iter().map(|&(_, value)| value), options.decimal);
        let numbers = numbers.map_err(|number| {
            let is_it =
                |&&(_, value): &&(usize, &[u8])| Unclear::of(value).as_ref() == Some(&number);
            let line = values
                .iter()
                .find(is_it)
                .map_or(0, |&(line, _)| line_of(line));
            TextError::UnclearNumbers {
                column: layout.column_name(at),
                line,
                number: Box::new(number),
                layout: Box::new(layout.clone()),
            }
        })?;
        layout.numbers = Some(numbers);
    }
    if let Some(at) = time {
        let times = rows.times(at, options.time_unit, options.time_format);
        let column = || layout.column_name(at);
        layout.times = Some(times.map_err(|fault| {
            match fault {
                TimeFault::Fraction(Found { line, value, .. }) => TextError::FractionOfTime {
                    column: column(),
                    line: line_of(line),
                    value: text(value),
                    layout: Box::new(layout.clone()),
                },
                TimeFault::UnitOfDates => TextError::UnitOfDates { column: column() },
                TimeFault::OtherDates(Found { line, value, what }) => TextError::OtherDates {
                    column: column(),
                    line: line_of(line),
                    value: text(value),
                    formats: (what.into_iter())
                        .filter_map(|format| Some((format, format.read(value)?)))
                        .collect(),
                    layout: Box::new(layout.clone()),
                },
            }
        })?);
    }
    Ok(Detected {
        layout,
        data: if has_header { lines[0].end } else { 0 },
        lines_before: head_lines
            + if has_header {
                lines_of(lines[0].text)
            } else {
                0
            },
        rows_end: end.checked_sub(1).map_or(0, |last| lines[last].end),
    })
}

/// Gives each field of `line` to `visit`. A malformed line still gives the fields
/// before the fault.
fn fields(line: &[u8], delimiter: Option<u8>, visit: impl FnMut(Field)) {
    let _ = each_field(line, delimiter, visit);
}

/// The first rows of a text.
#[derive(Clone, Copy)]
struct Rows<'a> {
    lines: &'a [Line<'a>],
    delimiter: Option<u8>,
}

impl<'a> Rows<'a> {
    /// Calls `visit` with each field of each row in one of `columns`: which of them, and its
    /// value.
    fn each<const N: usize>(self, columns: [usize; N], mut visit: impl FnMut(usize, &'a [u8])) {
        for &Line { text: line, .. } in self.lines {
            let mut at = 0;
            fields(line, self.delimiter, |f| {
                for (k, &column) in columns.iter().enumerate() {
                    if at == column {
                        visit(k, f.value(line));
                    }
                }
                at += 1;
            });
        }
    }

    /// Of the columns `ids` of a file of two kinds of node, the one that has digits only,
    /// when a prefix tells the two apart: every row has only digits there, and none has only
    /// digits in the other. An empty field says nothing of its column.
    fn column_of_digits(self, ids: [usize; 2]) -> Option<usize> {
        let (mut every, mut some) = ([true; 2], [false; 2]);
        self.each(ids, |k, id| {
            if !id.is_empty() {
                every[k] &= is_digits(id);
                some[k] |= is_digits(id);
            }
        });
        (0..2)
            .find(|&k| every[k] && some[k] && !some[1 - k])
            .map(|k| ids[k])
    }

    /// The type of the identifiers of the columns `ids`, those that a program wrote as decimals
    /// read as integers where they `are_decimal`, and why it is text when each of them is a decimal integer. An empty field says
    /// nothing: its row is invalid.
    fn guess_ids(self, ids: [usize; 2], are_decimal: bool) -> (IdType, Option<String>) {
        let (mut all_unsigned, mut all_signed, mut all_integers) = (true, true, true);
        let mut zero = None;
        self.each(ids, |_, id| {
            if id.is_empty() {
                return;
            }
            let decimal = decimal_id(id).filter(|_| are_decimal);
            let id = decimal.map_or(id, |decimal| &id[..decimal.digits]);
            let (fits_u64, fits_i64) = (unsigned(id, false).is_ok(), signed(id, false).is_ok());
            all_unsigned &= fits_u64;
            all_signed &= fits_i64;
            if starts_with_zero(id) {
                zero.get_or_insert_with(|| leading_zero(Some(id)));
            } else {
                all_integers &= fits_u64 || fits_i64;
            }
        });
        if all_unsigned {
            (IdType::Integer, None)
        } else if all_signed {
            (IdType::Signed, None)
        } else {
            let note = zero.unwrap_or_else(|| {
                "negative and above 2^63 - 1: no 64-bit integer type holds both".to_owned()
            });
            (IdType::String, all_integers.then_some(note))
        }
    }

    /// Whether two types of node may have identifiers of the columns `ids` in common, read as
    /// `read`: integers and names, but no addresses, hashes or UUIDs.
    fn may_share_ids(self, ids: [usize; 2], read: IdType) -> bool {
        match read {
            IdType::Hex => false,
            IdType::String => {
                let mut detector = Detector::new(IdColumnType::Utf8);
                self.each(ids, |_, id| detector.add(Key::Bytes(id)));
                matches!(detector.kind(), KeyKind::Integers | KeyKind::Bytes)
            }
            _ => true,
        }
    }

    /// The values of the column `at`, each with the place of its row's line.
    fn column(self, at: usize) -> Vec<(usize, &'a [u8])> {
        let mut values = Vec::with_capacity(self.lines.len());
        for line in self.lines {
            let one = Rows {
                lines: std::slice::from_ref(line),
                ..self
            };
            one.each([at], |_, value| values.push((line.index, value)));
        }
        values
    }

    /// The first integer that a program wrote as a decimal, `10.0`, when all those of a column
    /// of `ids` are. The two name the same nodes, so what is true of one is of the other: `11.0`
    /// is then `11` in both, also where the other has words or fractions.
    ///
    /// # Errors
    ///
    /// The column, and the place and the value of the first of these whose last digits are lost.
    fn decimal_ids(self, ids: [usize; 2]) -> Result<Option<String>, Found<'a, usize>> {
        let columns = ids.map(|at| {
            let mut values = self.column(at);
            values.retain(|(_, id)| !id.is_empty());
            values
        });
        let is_decimal = |values: &Vec<(usize, &[u8])>| {
            !values.is_empty() && values.iter().all(|(_, id)| decimal_id(id).is_some())
        };
        if !columns.iter().any(is_decimal) {
            return Ok(None);
        }
        let mut first = None;
        for (at, values) in ids.into_iter().zip(columns) {
            for (line, value) in values {
                match decimal_id(value) {
                    Some(id) if id.is_lost => {
                        return Err(Found {
                            line,
                            value,
                            what: at,
                        });
                    }
                    Some(_) => {
                        first.get_or_insert_with(|| String::from_utf8_lossy(value).into_owned());
                    }
                    None => {}
                }
            }
        }
        Ok(first)
    }

    /// How the column `at` of times is read, by the first of them, when the caller gave their
    /// `unit` or their `format`, or did not.
    fn times(
        self,
        at: usize,
        unit: Option<TimeUnit>,
        format: Option<TimeFormat>,
    ) -> Result<Times, TimeFault<'a>> {
        let mut values = self.column(at);
        values.retain(|(_, value)| !value.is_empty());
        let has_form = |form| {
            values
                .iter()
                .find(|(_, value)| written(value) == Some(form))
        };
        let first = values.iter().find_map(|(_, value)| written(value));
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
        if let Some(&(line, value)) = has_form(Written::Fraction) {
            return Err(TimeFault::Fraction(Found {
                line,
                value,
                what: (),
            }));
        }
        if let (None, Some(&(line, value))) = (first, values.first()) {
            let texts: Vec<_> = values.iter().map(|&(_, value)| value).collect();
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

/// The names of the header `line`, once `hold` has taken what they hold at the most: a
/// `String` each and its text, up to 3 bytes for each byte read (a byte that is not
/// UTF-8 becomes U+FFFD); and while one is made, its bytes with `""` as `"`, in a list up
/// to twice as long, and its text read as UTF-8, in a `String` up to twice as long, before
/// it is cut to its length.
fn names(
    line: &[u8],
    delimiter: Option<u8>,
    hold: &mut dyn FnMut(u64) -> Result<(), TextError>,
) -> Result<Vec<String>, TextError> {
    let (mut count, mut bytes, mut longest) = (0, 0, 0);
    fields(line, delimiter, |f| {
        let len = f.value(line).len();
        count += 1;
        bytes += len;
        longest = longest.max(len);
    });
    hold(widen(
        count * size_of::<String>() + 3 * bytes + 12 * longest,
    ))?;
    let mut names = Vec::with_capacity(count);
    fields(line, delimiter, |f| {
        // A name goes in one line of the summary.
        let in_line = |b| if matches!(b, b'\n' | b'\r') { b' ' } else { b };
        let text: Vec<u8> = f.unescaped(line).map(in_line).collect();
        let mut name = String::from_utf8_lossy(&text).into_owned();
        name.shrink_to_fit();
        names.push(name);
    });
    Ok(names)
}

/// The separator of a text among `separators`, and its first records with it, as `records`
/// gives them: the only one, or the mark that gives the first record that is not malformed two
/// fields or more, and more than half of the records as many. Not all of them: a malformed row
/// must be reported, not change the separator. A tab is one before the others, since a text has
/// few of them. Of two others:
///
/// 1. the second is the one that leaves every comma in a number, `anna;bruno;1,50`, as blanks
///    may do too;
/// 2. else one that gives every record as many fields, where the other does not;
/// 3. else one that makes names of the first record, by `says_names`, where the other does not;
/// 4. else nothing in the text says it.
///
/// With no such mark they are blanks (`None`), unless these give the first record one field: then
/// the first mark that gives it and more than half of the records two fields or more, whatever
/// their numbers, as in a list of neighbours. The first mark that gives more than half of the
/// records one number of fields comes before blanks too: the first record is then a line of text
/// above a table, and the text is refused. No ledger holds the records: those of two separators
/// are there at once, at the most.
///
/// # Errors
///
/// The two marks of case 4.
fn settle_delimiter<'a>(
    separators: impl Iterator<Item = Option<u8>> + Clone,
    records: impl Fn(Option<u8>) -> Vec<Line<'a>>,
    says_names: impl Fn(&[u8], Option<u8>) -> bool,
) -> Result<(Option<u8>, Vec<Line<'a>>), [Delimiter; 2]> {
    let mut one = separators.clone();
    if let (Some(only), None) = (one.next(), one.next()) {
        return Ok((only, records(only)));
    }
    let first = |lines: &[Line<'_>], d| lines.iter().find_map(|line| count(line.text, d));
    // How many of `lines` have a number of fields that is `such`.
    let having = |lines: &[Line<'_>], d, such: &dyn Fn(usize) -> bool| {
        let counts = lines.iter().filter_map(|line| count(line.text, d));
        counts.filter(|&c| such(c)).count()
    };
    let one_field = first(&records(None), None).unwrap_or(0) == 1;
    // The separator until now, its records, and whether each has as many fields.
    let mut found: Option<(u8, Vec<Line<'a>>, bool)> = None;
    let (mut any, mut below) = (None, None);
    for d in separators.flatten() {
        let mark = Some(d);
        let lines = records(mark);
        let Some(fields) = first(&lines, mark).filter(|&fields| fields > 1) else {
            if below.is_none() && has_table(&lines, mark) {
                below = mark;
            }
            continue;
        };
        let same = having(&lines, mark, &|c| c == fields);
        if 2 * same <= lines.len() {
            if any.is_none() && one_field && 2 * having(&lines, mark, &|c| c > 1) > lines.len() {
                any = mark;
            }
            continue;
        }
        let all = same == lines.len();
        let Some((before, their, their_all)) = &found else {
            if d == b'\t' {
                return Ok((mark, lines));
            }
            found = Some((d, lines, all));
            continue;
        };
        let is_decimal = *before == b',' && has_commas_in_numbers(&lines, mark, fields);
        let says = |lines: &[Line<'_>], d| {
            lines
                .first()
                .is_some_and(|line| says_names(line.text, Some(d)))
        };
        let is_it = match (is_decimal, all.cmp(their_all)) {
            (true, _) | (_, Ordering::Greater) => true,
            (_, Ordering::Less) => false,
            _ => match (says(&lines, d), says(their, *before)) {
                (one, other) if one == other => {
                    return Err([*before, d].map(Delimiter::Byte));
                }
                (one, _) => one,
            },
        };
        if is_it {
            found = Some((d, lines, all));
        }
    }
    if let Some((d, lines, _)) = found {
        // Blanks are in names too: only the numbers say that they separate the columns.
        if d == b',' {
            let blanks = records(None);
            let fields = first(&blanks, None).unwrap_or(0);
            let is_table = 2 * having(&blanks, None, &|c| c == fields) > blanks.len();
            if is_table && has_commas_in_numbers(&blanks, None, fields) {
                return Ok((None, blanks));
            }
        }
        return Ok((Some(d), lines));
    }
    let settled = any.or(below);
    Ok((settled, records(settled)))
}

/// Whether more than half of `lines` have one number of fields, two or more.
fn has_table(lines: &[Line<'_>], delimiter: Option<u8>) -> bool {
    let counts = lines.iter().filter_map(|line| count(line.text, delimiter));
    let mut counts: Vec<usize> = counts.collect();
    counts.sort_unstable();
    // What more than half have is in the middle.
    let middle = counts.get(counts.len() / 2).copied().unwrap_or(0);
    let same = counts.iter().filter(|&&count| count == middle).count();
    middle > 1 && 2 * same > lines.len()
}

/// Whether the text `sample`, which has no `\n`, has a `\r` that is in no quoted cell and may end
/// a line. The last byte may be one that ends a last line without its `\n`.
fn has_carriage_return(sample: &[u8]) -> bool {
    let mut quoted = false;
    sample[..sample.len() - 1].iter().any(|&b| {
        quoted ^= b == b'"';
        b == b'\r' && !quoted
    })
}

/// Whether each comma of `lines`, of so many `fields`, is in a field that is a number, beside the
/// two ends.
fn has_commas_in_numbers(lines: &[Line<'_>], delimiter: Option<u8>, fields: usize) -> bool {
    fields > 2
        && lines.iter().all(|line| {
            let mut all = true;
            self::fields(line.text, delimiter, |field| {
                let value = field.value(line.text);
                all &= !value.contains(&b',') || Numbers::is_one(value);
            });
            all
        })
}

/// The columns that `options` ask for, of a line of `columns` fields: the names of those asked
/// for by name, and the source and the target where there is no header. A position that the line
/// does not have is a name.
fn asked_for(options: &TextOptions, columns: usize) -> (Vec<&str>, [usize; 2]) {
    let place = |asked: &Option<String>| position(asked.as_ref()?).filter(|&p| p <= columns);
    let place = |asked: &Option<String>| place(asked).map(|p| p - 1);
    let others = [&options.weight, &options.time, &options.kind];
    let named = [&options.source, &options.target]
        .into_iter()
        .chain(others)
        .filter(|asked| place(asked).is_none())
        .flatten()
        .chain((options.extra.iter()).filter(|name| position(name).is_none_or(|p| p > columns)))
        .map(String::as_str)
        .collect();
    let ends = source_and_target(
        [place(&options.source), place(&options.target)],
        |at| others.iter().any(|asked| place(asked) == Some(at)),
        std::iter::empty(),
    );
    (named, ends)
}

/// The start of the row `line` as a line of text shows it: its fields with `, ` between them,
/// up to [`EXCERPT`] bytes of each and of all.
fn shown(line: &[u8], delimiter: Option<u8>) -> String {
    let mut text = Vec::with_capacity(2 * EXCERPT + 2);
    let mut first = true;
    fields(line, delimiter, |field| {
        if text.len() < EXCERPT {
            text.extend_from_slice(if first { &b""[..] } else { b", " });
            text.extend(field.unescaped(line).take(EXCERPT));
        }
        first = false;
    });
    text.truncate(EXCERPT);
    String::from_utf8_lossy(&text).into_owned()
}

/// The column that `asked` names, in a text of `columns` columns.
fn resolve(asked: &str, header: Option<&[String]>, columns: usize) -> Result<usize, TextError> {
    let names = header.unwrap_or_default().iter().map(String::as_str);
    column_at(asked, names, columns).map_err(|beyond| match (beyond, header) {
        (Some(position), _) => TextError::BeyondColumns { position, columns },
        (None, Some(names)) => TextError::UnknownColumn {
            name: asked.to_owned(),
            header: names.to_vec(),
        },
        (None, None) => TextError::NoHeader {
            name: asked.to_owned(),
        },
    })
}
