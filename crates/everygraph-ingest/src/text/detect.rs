// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of a text, from its first lines after its head.

use everygraph_format::columns::MAX_NAME_BYTES;

use super::format::Format;
use super::head::{DELIMITERS, Head, count};
use super::header::{
    COLUMNS, ends_of_types, first_line, is_of_names, is_short, names_ends, of_nodes, say_direction,
    source_and_target, types_before, types_by_role, types_in_order, types_of_ends, under_title,
};
use super::nameless::{self, Doubt, Nameless, NoEnd, Reading, RowNames, is_of_no_nodes};
use super::names::{ColumnNames, UnknownColumn, name_bytes};
use super::number::{Numbers, Unclear};
use super::options::{column_at, column_name, has_no_name, position};
use super::output::leading_zero;
use super::parse::{
    EXCERPT, Field, Within, decimal_id, each_field, is_blank, is_digits, is_empty, lines_of,
    signed, starts_with_zero, unsigned,
};
use super::records::{End, Records};
use super::time::{Written, written};
use super::time_format::TimeFormat;
use super::tuning::Tuning;
use super::{
    Delimiter, Direction, FirstLine, Header, IdType, IdsRead, Layout, NodeTypes, TextError,
    TextOptions, TimeUnit, Times, TypesFrom, find, widen,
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
pub(super) struct Line<'a> {
    /// The place, from 0, of the line it starts in.
    index: usize,
    pub(super) text: &'a [u8],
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

/// What takes the bytes of the names of a header from the budget.
pub(super) struct Hold<'a> {
    /// The bytes of a page, as the allocator of the budget has them.
    pub(super) page: u64,
    /// Takes so many bytes in all, before they are allocated.
    pub(super) take: &'a mut dyn FnMut(u64) -> Result<(), TextError>,
}

/// Settles the layout from `sample`, the first bytes of the text after its `head`
/// (`complete` if it is all of it). With `declares_types` the file says that its two columns
/// are nodes of two types.
/// The names of a header are made once `hold` has taken the most bytes that they hold.
pub(super) fn detect(
    sample: &[u8],
    complete: bool,
    declares_types: bool,
    head: Head,
    options: &TextOptions,
    tuning: &Tuning,
    hold: &mut Hold<'_>,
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
    let (_, ends) = asked_for(options, usize::MAX);
    let asked = [&options.source, &options.target].map(|name| name.as_deref());
    let (delimiter, lines) = settle_delimiter(
        separators(head.delimiter),
        |delimiter| records_of(sample, complete, delimiter, ROWS + 1, tuning),
        |line, delimiter| names_ends(line, delimiter, asked),
        (ends, last_asked_for(options)),
    )
    .map_err(|unclear| match unclear {
        NoSeparator::Several(marks) => TextError::UnclearSeparator(marks),
        NoSeparator::InBrackets { line, or_blanks } => TextError::InBrackets {
            or_blanks,
            line: head.lines + widen(line.index) + 1,
            row: String::from_utf8_lossy(&line.text[..line.text.len().min(EXCERPT)]).into_owned(),
        },
    })?;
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
        // Both types have the name of a column, and are no numbers: `1,2,5` is a row.
        Header::Auto
            if options.node_types.as_ref().is_some_and(|types| {
                let are_numbers = types.iter().all(|name| position(name).is_some());
                let types = types.each_ref().map(|name| Some(name.as_str()));
                !are_numbers && names_ends(lines[0].text, delimiter, types)
            }) =>
        {
            (true, FirstLine::Sure)
        }
        Header::Auto => {
            let only = complete && lines.len() == 1;
            let found = first_line(texts.clone(), delimiter, only, &named, first_ends);
            // KONECT, whose files declare two types, writes no header, but a person may add one.
            match declares_types && found != (true, FirstLine::Sure) {
                true => (false, FirstLine::Sure),
                false => found,
            }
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
    let line = lines.first().map_or(&b""[..], |line| line.text);
    let first_rows = lines.get(1..).unwrap_or_default();
    let is_short = options.header != Header::Absent
        && !declares_types
        && is_short(line, first_rows, delimiter, has_header);
    let (has_header, first_line) = match is_short && !has_header {
        true => (true, FirstLine::Sure),
        false => (has_header, first_line),
    };
    let first = nameless::Head {
        line,
        rows: first_rows,
        delimiter,
        two_types: declares_types || options.node_types.is_some() || options.types.is_some(),
    };
    let mut header = has_header
        .then(|| names(line, delimiter, usize::from(is_short), hold))
        .transpose()?;
    let end = (ROWS + usize::from(has_header)).min(lines.len());
    let rows = Rows {
        lines: &lines[usize::from(has_header)..end],
        delimiter,
    };
    // The first row that is not malformed says how many fields every row has.
    let columns = match &header {
        Some(names) => names.len() + usize::from(is_short),
        None => (rows
            .lines
            .iter()
            .find_map(|line| count(line.text, delimiter)))
        .unwrap_or(2),
    };

    let head_lines = head.lines;
    let direction = head.direction;
    // Where the columns are when `nameless` is the one that a header of one name fewer leaves out.
    let places = |nameless: Option<Nameless>, passed: &[usize]| {
        let names = header.as_deref();
        let given = names.unwrap_or_default().iter().map(String::as_str);
        let blank = |at: Nameless| (nameless == Some(at)).then_some("").into_iter();
        let given = blank(Nameless::Rows)
            .chain(given)
            .chain(blank(Nameless::Last));
        Places::of(options, names.is_some().then_some(given), columns, passed)
    };
    let mut answer = if is_short {
        let is_header =
            options.header == Header::Present || is_of_names(line, delimiter, false, &named);
        let names = header.as_deref().unwrap_or_default();
        short_header(first, is_header, names, direction, &places)?
    } else {
        whole_header(
            first,
            header.as_deref().unwrap_or_default(),
            direction,
            &places,
        )?
    };
    let of_every_row = nameless::Head {
        rows: if has_header { first_rows } else { &lines },
        ..first
    };
    let names = header.as_deref().unwrap_or_default();
    let doubt = doubt(
        of_every_row,
        names,
        columns,
        direction,
        &mut answer,
        &places,
    );
    let Answer {
        places,
        others,
        nameless,
        empty,
        row_names,
        if_last,
        ..
    } = answer;
    if is_short {
        let names = header.get_or_insert_default();
        let at = if nameless == Some(Nameless::Last) {
            names.len()
        } else {
            0
        };
        names.insert(at, String::new());
    }
    let Places {
        ends: ids_at,
        weight,
        time,
        types,
        extra,
        ..
    } = places;
    if ids_at[0] == ids_at[1] {
        return Err(TextError::SameColumn(column_name(
            header.as_deref(),
            ids_at[0],
        )));
    }
    let names = header.as_deref().unwrap_or_default();
    let ends = ids_at.map(|at| names.get(at).map_or("", String::as_str));
    let is_asked = [options.source.is_some(), options.target.is_some()];
    if let Some(column) =
        of_nodes(names.iter().map(String::as_str)).filter(|_| is_asked == [false; 2])
    {
        return Err(TextError::OfNodes(column.to_owned()));
    }
    let node_types = match &options.node_types {
        _ if types.is_some() => None,
        Some(given) => {
            let (columns, given_names) =
                ((ids_at, [weight, time]), names.iter().map(String::as_str));
            let names = match others.is_some() || doubt.is_some() {
                // The refusal has the types in the order of each pair of ends.
                true => types_in_order(given, columns, given_names, is_asked),
                false => types_of_ends(given, columns, given_names, is_asked)
                    .map_err(TextError::CrossedType)?,
            };
            Some(NodeTypes {
                names,
                from: TypesFrom::Caller,
            })
        }
        None if declares_types => Some(NodeTypes {
            names: ["left", "right"].map(str::to_owned),
            from: TypesFrom::Comment,
        }),
        None => types_by_role(ends).map(|names| NodeTypes {
            names,
            from: TypesFrom::Header,
        }),
    };
    let read = |at: &[usize]| -> Result<IdsRead, TextError> {
        let decimal = match options.ids {
            // Text is kept as it is written.
            IdType::String => None,
            _ => rows
                .decimal_ids(at)
                .map_err(|found| TextError::LostDigits {
                    column: column_name(header.as_deref(), found.what),
                    line: head.lines + widen(found.line) + 1,
                    value: String::from_utf8_lossy(found.value).into_owned(),
                })?,
        };
        let (read, note) = match options.ids {
            IdType::Auto => rows.guess_ids(at, decimal.is_some()),
            given => (given, None),
        };
        Ok(IdsRead {
            read,
            note,
            decimal,
        })
    };
    // The two columns name the same nodes, so what is true of one is of the other; not where
    // they are nodes of two types.
    let ids = if node_types.is_some() {
        [read(&ids_at[..1])?, read(&ids_at[1..])?]
    } else {
        let ids = read(&ids_at)?;
        [ids.clone(), ids]
    };
    let skipped = head_lines.min(options.skip_lines);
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
        types,
        extra,
        empty,
        row_names,
        if_last: if_last.map(|table| {
            let line = head_lines + widen(lines[0].index) + 1;
            (line, Box::new(table))
        }),
        ids,
        ids_asked: options.ids != IdType::Auto,
        node_types,
        one_set: false,
        on_invalid: options.on_invalid,
        nodes: None,
    };
    layout.one_set = layout.node_types.is_none()
        && layout.types.is_none()
        && !layout.names_direction()
        && rows.may_share_ids(ids_at, layout.ids[0].read);
    if let Some(readings) = others {
        return Err(TextError::Nameless {
            names: is_short.then(|| columns - 1),
            line: head_lines + widen(lines[0].index) + 1,
            readings,
            layout: layout.of_refusal(),
        });
    }
    if let Some(doubt) = doubt {
        return Err(TextError::Doubtful {
            doubt: Box::new(doubt),
            short: is_short.then(|| head_lines + widen(lines[0].index) + 1),
            layout: layout.of_refusal(),
        });
    }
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
                layout: layout.of_refusal(),
            }
        })?;
        layout.numbers = Some(numbers);
    }
    if let Some(at) = time {
        let times = rows.times(at, options.time_unit, options.time_format);
        let column = layout.column_name(at);
        layout.times = Some(times.map_err(|fault| {
            match fault {
                TimeFault::Fraction(Found { line, value, .. }) => TextError::FractionOfTime {
                    column,
                    line: line_of(line),
                    value: text(value),
                    layout: layout.of_refusal(),
                },
                TimeFault::UnitOfDates => TextError::UnitOfDates { column },
                TimeFault::OtherDates(Found { line, value, what }) => TextError::OtherDates {
                    column,
                    line: line_of(line),
                    value: text(value),
                    formats: (what.into_iter())
                        .filter_map(|format| Some((format, format.read(value)?)))
                        .collect(),
                    layout: layout.of_refusal(),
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
    fn each(self, columns: &[usize], mut visit: impl FnMut(usize, &'a [u8])) {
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

    /// The type of the identifiers of the columns `ids`, those that a program wrote as decimals
    /// read as integers where they `are_decimal`, and why it is text when each of them is a decimal
    /// integer or a list of them. An empty field says nothing: its row is invalid.
    fn guess_ids(self, ids: &[usize], are_decimal: bool) -> (IdType, Option<String>) {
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
            let note = all_integers.then_some(note);
            (IdType::String, note.or_else(|| self.a_list_in(ids)))
        }
    }

    /// That a list of neighbours is one node: `1,2,3` or `1 2`, where every identifier of a column of
    /// `ids` is a list of integers, or one of them.
    fn a_list_in(self, ids: &[usize]) -> Option<String> {
        let (mut are_lists, mut list) = ([true; 2], None);
        self.each(ids, |k, id| {
            let numbers = list_of_integers(id);
            are_lists[k] &= numbers.is_some();
            // `1,2` may be a number and its decimals.
            let is_number = id.iter().all(|&b| b.is_ascii_digit() || b == b',');
            let is_list = |numbers| numbers > 2 || numbers == 2 && !is_number;
            if numbers.is_some_and(is_list) {
                list.get_or_insert((k, id));
            }
        });
        let (_, id): (usize, &[u8]) = list.filter(|&(k, _)| are_lists[k])?;
        let id = String::from_utf8_lossy(&id[..id.len().min(EXCERPT)]);
        Some(format!("{id} is one node, and no list of nodes"))
    }

    /// Whether two types of node may have identifiers of the columns `ids` in common, read as
    /// `read`: integers and names, but no addresses, hashes or UUIDs.
    fn may_share_ids(self, ids: [usize; 2], read: IdType) -> bool {
        match read {
            IdType::Hex => false,
            IdType::String => {
                let mut detector = Detector::new(IdColumnType::Utf8);
                self.each(&ids, |_, id| detector.add(Key::Bytes(id)));
                detector.kind() == KeyKind::Bytes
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
            one.each(&[at], |_, value| values.push((line.index, value)));
        }
        values
    }

    /// The first integer that a program wrote as a decimal, `10.0`, when all those of a column
    /// of `ids`, the columns of the same nodes, are. What is true of one is of the other: `11.0`
    /// is then `11` in both, also where the other has words or fractions.
    ///
    /// # Errors
    ///
    /// The column, and the place and the value of the first of these whose last digits are lost.
    fn decimal_ids(self, ids: &[usize]) -> Result<Option<String>, Found<'a, usize>> {
        let columns = ids.iter().map(|&at| {
            let mut values = self.column(at);
            values.retain(|(_, id)| !id.is_empty());
            values
        });
        let columns: Vec<_> = columns.collect();
        let is_decimal = |values: &Vec<(usize, &[u8])>| {
            !values.is_empty() && values.iter().all(|(_, id)| decimal_id(id).is_some())
        };
        if !columns.iter().any(is_decimal) {
            return Ok(None);
        }
        let mut first = None;
        for (&at, values) in ids.iter().zip(columns) {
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

/// The names of the header `line`, once `hold` has taken what they hold at the most: what
/// each [takes](name_bytes), of up to 3 bytes for each byte read (a byte that is not
/// UTF-8 becomes U+FFFD); and while one is made, its bytes with `""` as `"`, in a list up
/// to twice as long, and its text read as UTF-8, in a `String` up to twice as long, before
/// it is cut to its length. The list has room for so many `more`.
fn names(
    line: &[u8],
    delimiter: Option<u8>,
    more: usize,
    hold: &mut Hold<'_>,
) -> Result<Vec<String>, TextError> {
    let (mut count, mut bytes, mut longest) = (0, 0, 0);
    fields(line, delimiter, |f| {
        let len = f.value(line).len();
        count += 1;
        bytes += name_bytes(3 * len, hold.page);
        longest = longest.max(len);
    });
    let more_names = widen(more) * name_bytes(0, hold.page);
    (hold.take)(bytes + more_names + widen(12 * longest))?;
    let mut names = Vec::with_capacity(count + more);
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

/// What the first records of a text are by one separator.
struct Read {
    /// The mark; blanks when `None`.
    mark: Option<u8>,
    /// Whether it can separate the columns: more than half of the records have two or more, and
    /// none of the first two ends [inside a bracket](cuts_a_bracket).
    can: bool,
    /// Whether it could but for the brackets.
    is_in_brackets: bool,
    /// Whether it could but for the brackets, and [more than half of the records](is_outside) have
    /// one outside them.
    is_outside_too: bool,
    /// Whether it is a tab after another mark in every record.
    after_a_mark: AfterMark,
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
    /// Whether they are by another mark than the comma, and [`has_commas_in_numbers`].
    has_commas_in_numbers: bool,
    /// Whether the first record names both ends.
    names_ends: bool,
}

impl Read {
    fn new<'a>(
        mark: Option<u8>,
        lines: &[Line<'a>],
        names_ends: impl Fn(&'a [u8], Option<u8>) -> bool,
        ends: [usize; 2],
    ) -> Self {
        let counts: Vec<_> = lines.iter().map(|line| count(line.text, mark)).collect();
        let has_most = |counts: &[Option<usize>], columns: usize| {
            let same = counts.iter().filter(|&&count| count == Some(columns));
            columns > 1 && 2 * same.count() > counts.len()
        };
        let first = counts.iter().flatten().next().copied().unwrap_or(0);
        let under_first = counts.get(1).copied().flatten();
        let (mut separated, mut cut) = (0, 0);
        for (line, count) in lines.iter().zip(&counts) {
            if count.is_some_and(|columns| columns > 1) {
                separated += 1;
                cut += usize::from(cuts_a_bracket(line.text, mark));
            }
        }
        let is_most = |records: usize| 2 * records > lines.len();
        let is_in_brackets = is_most(separated) && !is_most(separated - cut);
        let outside = |line: &&Line<'_>| mark.is_some_and(|mark| is_outside(line.text, mark));
        Self {
            mark,
            can: is_most(separated - cut),
            is_in_brackets,
            is_outside_too: is_in_brackets && is_most(lines.iter().filter(outside).count()),
            after_a_mark: match mark {
                Some(b'\t') => AfterMark::of(lines),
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
            has_commas_in_numbers: mark != Some(b',') && has_commas_in_numbers(lines, mark, ends),
            names_ends: (lines.first()).is_some_and(|line| names_ends(line.text, mark)),
        }
    }

    /// The most columns of the first two records.
    fn columns(&self) -> usize {
        self.first.max(self.under_first.unwrap_or_default())
    }
}

/// Why no separator is taken.
enum NoSeparator<'a> {
    /// These can be it, and no sign tells one of them from the others.
    Several(Vec<Delimiter>),
    /// Those that could are in brackets, as in this record: `(1, 2)`.
    InBrackets {
        line: Line<'a>,
        /// [`TextError::InBrackets`].
        or_blanks: bool,
    },
}

/// The separator of a text among `separators`, and its first records with it, as `records`
/// gives them: the only mark that can separate them ([`Read::can`]), else blanks. A malformed row
/// changes neither: it is reported. A tab [after each](AfterMark::Each) other mark is a blank of it.
///
/// Between two marks, or a mark and blanks, the text must show which one it is, or a wrong graph
/// would come out with nothing said. One of these signs is enough, when it holds for one mark
/// alone:
///
/// 1. the first record names both ends by it, as `names_ends` says: `from,to,note`;
/// 2. it is a tab, and every record has as many columns, or the first one fewer ([`Nameless`]): text
///    has few tabs. Not where another mark
///    is right before the first of each: `Verdi, Inc.,<tab>Bianchi`;
/// 3. it is blanks, beside the comma only, and each record has [integer ends](has_integer_ends):
///    `1 2 a,b`. Where one has [no more than digits](has_groups_of_digits) before its first
///    comma, it may be a phone number, `333 123 4567,347 765 4321`, and then this is a sign of
///    the second list;
/// 4. every comma is in a number by it, and in no end of an edge: `anna;bruno;1,50`. It is no
///    comma, and no blanks.
///
/// Where none of these holds for any, one of these is, in the same way:
///
/// 5. it is the only mark of the first record, and makes a table ([`Read::is_table`]). Where the
///    first record has two columns, or another number than the second, no other mark may give the
///    records under it one number of columns: it is then a title, `Payments, December 2026`;
/// 6. it is blanks, and sign 4 holds for them: `anna bruno 1,50`. `Via Roma 12,45` is the same,
///    so that this beside sign 5 is no choice.
///
/// One name of a pair, or `weight`, is no sign: `Date, Time` may be the name of one column.
/// Blanks are in values too, and a tab is one of them. So they count beside a mark only where
/// they make a table and no tab does: with a sign, or when no mark makes one.
///
/// Where every record after the first starts with a word that ends with `:`, as `0: 1` does, the colon
/// may be the mark, or be of a name, or the record a node and its neighbours: nothing says which.
///
/// Of the marks that no sign tells apart, one that gives fewer columns than the last that is
/// `asked` for by its position is not it.
///
/// The records of one separator are there at once, and no ledger holds them.
///
/// # Errors
///
/// Why none is taken.
fn settle_delimiter<'a>(
    separators: impl Iterator<Item = Option<u8>> + Clone,
    records: impl Fn(Option<u8>) -> Vec<Line<'a>>,
    names_ends: impl Fn(&[u8], Option<u8>) -> bool,
    (ends, asked): ([usize; 2], usize),
) -> Result<(Option<u8>, Vec<Line<'a>>), NoSeparator<'a>> {
    let mut one = separators.clone();
    if let (Some(only), None) = (one.next(), one.next()) {
        return Ok((only, records(only)));
    }
    let read = |mark| Read::new(mark, &records(mark), &names_ends, ends);
    let all: Vec<Read> = (separators.filter(Option::is_some).map(read))
        .filter(|read| read.after_a_mark != AfterMark::Each)
        .collect();
    let in_first = all.iter().filter(|read| read.first > 1).count();
    let marks: Vec<&Read> = all.iter().filter(|read| read.can).collect();
    let has_tabs =
        (marks.iter()).any(|read| read.mark == Some(b'\t') && (read.is_table || read.is_whole));
    let blanks = read(None);
    // What is looked at where nothing can separate them.
    let in_brackets = (all.iter().chain([&blanks]))
        .find(|read| read.is_in_brackets && !blanks.can)
        .map(|read| read.mark);
    let can_be_blanks = blanks.can;
    let blanks = Some(blanks).filter(|blanks| blanks.can && blanks.is_table && !has_tabs);
    let has_commas = marks.iter().any(|read| read.mark == Some(b','));
    let has_only_commas = marks.iter().all(|read| read.mark == Some(b','));
    let by_blanks = blanks.as_ref().map_or(Vec::new(), |_| records(None));
    let has_integers = !by_blanks.is_empty()
        && by_blanks
            .iter()
            .all(|line| has_integer_ends(line.text, ends));
    let has_groups = by_blanks.iter().any(|line| has_groups_of_digits(line.text));
    let has_commas_in_numbers = |read: &Read| has_commas && read.has_commas_in_numbers;

    let in_brackets_by = |mark| {
        let mut lines = records(mark).into_iter();
        let line = lines.find(|line| cuts_a_bracket(line.text, mark));
        NoSeparator::InBrackets {
            line: line.expect("some are in brackets"),
            or_blanks: can_be_blanks,
        }
    };

    let is_strong = |read: &&&Read| {
        read.names_ends
            || match read.mark {
                None => has_only_commas && has_integers && !has_groups,
                Some(b'\t') if read.is_whole && read.after_a_mark == AfterMark::No => true,
                Some(_) => has_commas_in_numbers(read),
            }
    };
    let is_weak = |read: &&&Read| match read.mark {
        None => has_commas_in_numbers(read) || has_integers,
        mark => {
            let is_under_title = |other: &Read| other.mark != mark && other.under_first.is_some();
            let is_like_second = read.under_first == Some(read.first);
            let is_title = (read.first == 2 || !is_like_second) && all.iter().any(is_under_title);
            in_first == 1 && read.first > 1 && read.is_table && !is_title
        }
    };
    let both: Vec<&Read> = marks.iter().copied().chain(&blanks).collect();
    let strong: Vec<_> = both.iter().filter(is_strong).collect();
    let weak: Vec<_> = both.iter().filter(is_weak).collect();
    let settled = match (&strong[..], &weak[..]) {
        ([one], _) => one.mark,
        ([], [one]) if one.mark.is_some() || has_only_commas => one.mark,
        _ => {
            let has_table = marks.iter().any(|read| read.is_table);
            let has_sign = |read: &&Read| is_strong(&read) || is_weak(&read);
            let can_be = |read: &&Read| read.mark.is_some() || !has_table || has_sign(read);
            let mut can: Vec<&Read> = both.into_iter().filter(can_be).collect();
            let has_asked = |read: &&Read| read.columns() >= asked;
            if can.iter().all(|read| read.mark.is_some()) && can.iter().any(has_asked) {
                can.retain(has_asked);
            }
            match (&can[..], in_brackets) {
                ([], Some(mark)) => return Err(in_brackets_by(mark)),
                ([], None) => None,
                ([one], _) => one.mark,
                _ => {
                    let named =
                        |mark: Option<u8>| mark.map_or(Delimiter::Whitespace, Delimiter::Byte);
                    let marks = can.into_iter().map(|read| named(read.mark));
                    return Err(NoSeparator::Several(marks.collect()));
                }
            }
        }
    };
    let lines = records(settled);
    // What the first line names says nothing.
    let rows = lines.get(1..).filter(|rows| !rows.is_empty());
    let rows = rows.unwrap_or(&lines);
    let has_colon = |line: &Line<'_>| starts_with_colon(line, settled);
    if settled != Some(b':') && !rows.is_empty() && rows.iter().all(has_colon) {
        let mark = settled.map_or(Delimiter::Whitespace, Delimiter::Byte);
        return Err(NoSeparator::Several(vec![Delimiter::Byte(b':'), mark]));
    }
    // A mark that is in names and between them too: `Acme "Foo, Bar" Inc,Beta`.
    let outside = all.iter().find(|read| read.is_outside_too);
    if let (None, Some(read)) = (settled, outside) {
        return Err(in_brackets_by(read.mark));
    }
    Ok((settled, lines))
}

/// What is right before the tabs of the first records.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterMark {
    /// Another mark before the first tab of each, and a tab, or the end, after each such mark:
    /// `1,<tab>2`, as a program prints `"%d,\t%d"`.
    Each,
    /// Another mark before the first tab of each: `Verdi, Inc.,<tab>Bianchi`.
    First,
    No,
}

impl AfterMark {
    fn of(lines: &[Line<'_>]) -> Self {
        let before = |line: &Line<'_>| {
            let before = line.text[..find(b'\t', line.text)?].trim_ascii_end();
            let mark = before.last().copied();
            mark.filter(|mark| matches!(mark, b',' | b';' | b'|'))
        };
        let is_each = |line: &Line<'_>, mark: u8| {
            let (mut past, mut all) = (None, true);
            fields(line.text, Some(mark), |field| {
                if let Some(past) = past.replace(field.past(line.text)) {
                    // The mark itself is after what is past.
                    let after = line.text[past..].trim_ascii_start().get(1..);
                    let after = after.unwrap_or_default().iter().find(|b| **b != b' ');
                    all &= after.is_none_or(|b| matches!(b, b'\t' | b'\r'));
                }
            });
            all
        };
        let mut found = Self::Each;
        for line in lines {
            match before(line) {
                None => return Self::No,
                Some(mark) if !is_each(line, mark) => found = Self::First,
                Some(_) => {}
            }
        }
        found
    }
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

/// Whether one of the first two fields of `line` ends inside a bracket, or a text in quotes, that
/// is closed after it: no table has such a name. `1 2 {'weight': 3, 'year': 2020}`, as `NetworkX`
/// writes it, and `anna bruno "hello, world"` are no rows of the comma, and `(1, 2)` is none of
/// blanks.
fn cuts_a_bracket(line: &[u8], delimiter: Option<u8>) -> bool {
    let (mut at, mut ends) = (0, [line.len(); 2]);
    fields(line, delimiter, |field| {
        if let Some(end) = ends.get_mut(at) {
            *end = field.past(line);
        }
        at += 1;
    });
    let (mut within, mut at_ends) = (Within::default(), [None::<Within>; 2]);
    for (at, &b) in line.iter().enumerate() {
        for (end, at_end) in ends.iter().zip(&mut at_ends) {
            if *end == at {
                *at_end = Some(within);
            }
        }
        within.pass(b);
        if at_ends
            .iter()
            .flatten()
            .any(|at_end| at_end.is_left_at(&within))
        {
            return true;
        }
    }
    false
}

/// Whether `line`, separated by blanks, has an integer at both `ends`, and another field.
fn has_integer_ends(line: &[u8], ends: [usize; 2]) -> bool {
    let (mut columns, mut integers) = (0, 0);
    fields(line, None, |field| {
        integers += usize::from(ends.contains(&columns) && is_digits(field.value(line)));
        columns += 1;
    });
    integers == 2 && columns > 2
}

/// Whether the first word of `line` ends with `:` and has no `mark`: `0: 1`, and not
/// `1,2,{'weight': 3}`.
fn starts_with_colon(line: &Line<'_>, mark: Option<u8>) -> bool {
    let mut first = None;
    fields(line.text, None, |field| {
        let word = field.value(line.text);
        first.get_or_insert(word.ends_with(b":") && !mark.is_some_and(|mark| word.contains(&mark)));
    });
    first == Some(true)
}

/// How many integers `id` is a list of: `1,2,3`, `1; 2`, `1 2 3`, `[1, 2]`. `None` for no list, and for
/// `1,234,567`, which may be one number.
fn list_of_integers(id: &[u8]) -> Option<usize> {
    let within = [(b"[", b"]"), (b"{", b"}"), (b"(", b")")];
    let id = (within.into_iter())
        .find_map(|(open, close)| id.strip_prefix(open)?.strip_suffix(close))
        .unwrap_or(id);
    let (mut numbers, mut of_three) = (0, true);
    let parts = id.split(|b| matches!(b, b',' | b';' | b' '));
    for number in parts.filter(|part| !part.is_empty()) {
        if !is_digits(number) {
            return None;
        }
        of_three &= numbers == 0 || number.len() == 3;
        numbers += 1;
    }
    (numbers < 2 || !of_three).then_some(numbers)
}

/// Whether `line` has only digits and blanks before a comma.
fn has_groups_of_digits(line: &[u8]) -> bool {
    let before = find(b',', line).map(|comma| &line[..comma]);
    before.is_some_and(|text| text.iter().all(|&b| b.is_ascii_digit() || is_blank(b)))
}

/// Whether every comma of `lines` is in a number, and none in one of the `ends` but that of an
/// integer with a fraction of zeros: `10,0`.
fn has_commas_in_numbers(lines: &[Line<'_>], delimiter: Option<u8>, ends: [usize; 2]) -> bool {
    lines.iter().all(|line| {
        let (mut at, mut all) = (0, true);
        let read = each_field(line.text, delimiter, |field| {
            let value = field.value(line.text);
            all &= !value.contains(&b',')
                || Numbers::is_one(value) && (!ends.contains(&at) || decimal_id(value).is_some());
            at += 1;
        });
        all && (read.is_ok() || !line.text.contains(&b','))
    })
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

/// The last of the positions, from 1, that `options` ask for; 0 without one.
fn last_asked_for(options: &TextOptions) -> usize {
    let one = [
        &options.source,
        &options.target,
        &options.weight,
        &options.time,
    ];
    let types = options.types.iter().flatten();
    let asked = (one.into_iter().flatten())
        .chain(types)
        .chain(&options.extra);
    asked
        .filter_map(|name| position(name))
        .max()
        .unwrap_or_default()
}

/// The columns that `options` ask for, of a line of `columns` fields: the names of those asked
/// for by name, and the source and the target where there is no header. A position that the line
/// does not have is a name.
fn asked_for(options: &TextOptions, columns: usize) -> (Vec<&str>, [usize; 2]) {
    let at = |name: &String| position(name).filter(|&p| p <= columns).map(|p| p - 1);
    let place = |asked: &Option<String>| asked.as_ref().and_then(at);
    let others = [&options.weight, &options.time];
    let types = options.types.iter().flatten();
    let named = [&options.source, &options.target]
        .into_iter()
        .chain(others)
        .flatten()
        .chain(types.clone())
        .chain(&options.extra)
        .filter(|&name| at(name).is_none())
        .map(String::as_str)
        .collect();
    let ends = source_and_target(
        [place(&options.source), place(&options.target)],
        |column| {
            let mut others = others.into_iter().flatten().chain(types.clone());
            others.any(|name| at(name) == Some(column))
        },
        &[],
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

/// What the column without a name is, as [`nameless`] says.
struct Answer {
    /// The columns by the first answer.
    places: Places,
    /// The tables that the text may be, where it is not known to be the first of them.
    others: Option<Vec<Reading>>,
    /// Which name a header of one name fewer leaves out.
    nameless: Option<Nameless>,
    /// [`Layout::empty`].
    empty: Vec<usize>,
    /// The columns without a name that are no end of an edge.
    passed: Vec<usize>,
    /// [`Layout::row_names`].
    row_names: Option<RowNames>,
    /// The table if the last column has no name, where the first line may lack that name or that of
    /// the first column, and is read as the common one: the first numbers the rows.
    if_last: Option<Reading>,
}

/// Gives where the columns are when this name is the one that is left out, and these columns are
/// passed over.
type FindPlaces<'a> = dyn Fn(Option<Nameless>, &[usize]) -> Result<Places, TextError> + 'a;

/// The answer of a first line with these `names`, one fewer than the `columns` of each row. Where
/// one of them is blank too, and its column is an end by an answer that nobody asked for it, the
/// table is refused with no answer: two columns are then without a name, and no form of the list of
/// [`nameless::of_whole`] is looked for. So it is where the line has more than one answer, and an
/// end of one only by its place [seldom has nodes](seldom_has_nodes). Two names that say a
/// direction, and a blank after both ends, leave the answers as they are.
fn short_header(
    head: nameless::Head<'_>,
    is_header: bool,
    names: &[String],
    direction: Option<Direction>,
    places: &FindPlaces<'_>,
) -> Result<Answer, TextError> {
    let columns = names.len() + 1;
    let rows = places(Some(Nameless::Rows), &[0]);
    let last = places(Some(Nameless::Last), &[columns - 1]);
    let ends = [&rows, &last].map(|places| Some(places.as_ref().ok()?.ends));
    let (left, is_read) = nameless::of_short(head, is_header, ends);
    // The first name is of the second column where the first names the rows.
    let has_blank_end = |places: &Result<Places, TextError>, first: usize| {
        let is_end = |at: usize| places.as_ref().is_ok_and(|places| places.finds(at));
        (0..names.len()).any(|at| has_no_name(&names[at]) && is_end(at + first))
    };
    let is_open = has_blank_end(&rows, 1) || has_blank_end(&last, 0);
    let is_read = is_read && !is_open;
    let of = |at: &Nameless| {
        let (places, first) = match at {
            Nameless::Rows => (&rows, 1),
            _ => (&last, 0),
        };
        Some((places.as_ref().ok()?, first))
    };
    // An end of an answer that only its place says, and that may be none, is a second question.
    let is_doubted = |(places, first): (&Places, usize)| {
        let is_none = |at: usize| places.finds(at) && seldom_has_nodes((names, first), head, at);
        !places.name_direction && places.ends.into_iter().any(is_none)
    };
    let is_open = is_open || left.iter().filter_map(of).any(is_doubted);
    let answers = (left.iter().filter(|_| !is_open))
        .filter_map(|at| Some(of(at)?.0.reading(at.clone(), direction)));
    let mut answers: Vec<Reading> = answers.collect();
    let if_last = (is_read && answers.len() > 1)
        .then(|| answers.swap_remove(1))
        .filter(|last| !last.has_the_columns_of(&answers[0]));
    let others = (!is_read).then_some(answers);
    let is_last = match left.first() {
        Some(first) => *first != Nameless::Rows,
        None => rows.is_err() && last.is_ok(),
    };
    // The two ends are asked for by their places: what the last column has changes nothing.
    let are_said = matches!((&rows, &last), (Ok(rows), Ok(last)) if last.are_said()
        && last.reading(Nameless::Last, direction).has_the_columns_of(&rows.reading(Nameless::Rows, direction)));
    let (left_out, first) = if is_last { (columns - 1, 0) } else { (0, 1) };
    let places = if is_last { last? } else { rows? };
    let blank = (0..names.len()).filter(|&at| has_no_name(&names[at]));
    let blank = (blank.map(|at| at + first)).filter(|&at| !places.asks_for(at));
    Ok(Answer {
        others,
        row_names: (is_read && !is_last).then(|| head.column(0).row_names()),
        if_last,
        nameless: Some(if is_last {
            Nameless::Last
        } else {
            Nameless::Rows
        }),
        // A mark ends each row.
        empty: (is_read && is_last && !are_said)
            .then_some(columns - 1)
            .into_iter()
            .collect(),
        passed: blank.chain([left_out]).collect(),
        places,
    })
}

/// The answer of a header with these `names`, one for each column, or of a text without one, as
/// [`nameless::of_whole`] says it.
fn whole_header(
    head: nameless::Head<'_>,
    names: &[String],
    direction: Option<Direction>,
    places: &FindPlaces<'_>,
) -> Result<Answer, TextError> {
    let all = places(None, &[])?;
    let looked_at = names.len().min(COLUMNS);
    let nameless: Vec<usize> = (0..looked_at)
        .filter(|&at| has_no_name(&names[at]) && !all.asks_for(at))
        .collect();
    if nameless.is_empty() {
        return Ok(Answer {
            places: all,
            others: None,
            nameless: None,
            empty: Vec::new(),
            passed: Vec::new(),
            row_names: None,
            if_last: None,
        });
    }
    let columns = head.columns(looked_at);
    let mut empty = nameless.clone();
    empty.retain(|&at| columns[at].has_no_value());
    let is_called = !names[0].trim().is_empty();
    let names_rows =
        nameless[0] == 0 && !empty.contains(&0) && head.names_rows(columns[0], is_called);
    let rows: &[usize] = if names_rows { &[0] } else { &[] };
    let passing = |passed: &[usize]| places(None, passed);
    let (mut tables, is_read) =
        nameless::of_whole(&nameless, [&empty, rows], passing, |places| places.ends)?;
    let reading =
        |(nameless, places): &(Nameless, Places)| places.reading(nameless.clone(), direction);
    let mut others = (!is_read).then(|| tables.iter().map(reading).collect());
    // A column with a name may be no end either: each answer then says what it is too.
    let is_open = |places: &Places, at: usize| {
        places.finds(at) && !places.name_direction && seldom_has_nodes((names, 0), head, at)
    };
    let has_two = |(_, places): &(Nameless, Places)| {
        (places.ends.into_iter()).any(|at| !nameless.contains(&at) && is_open(places, at))
    };
    // Those that are passed over by the list, for sure.
    let passed = [&empty[..], if is_read { rows } else { &[] }].concat();
    let is_blank = |at: &usize| nameless.contains(at) && !passed.contains(at);
    // One that is an end of the table that is read is so because no other column is left.
    let is_other = |at: &usize| !is_read || !tables[0].1.ends.contains(at);
    if (nameless.iter()).any(|at| is_blank(at) && is_other(at)) && tables.iter().any(has_two) {
        let is_question = |at: &usize| {
            is_blank(at)
                || !all.asks_for(*at)
                    && !nameless.contains(at)
                    && seldom_has_nodes((names, 0), head, *at)
        };
        let questions: Vec<usize> = (0..looked_at).filter(is_question).collect();
        let found = nameless::of_questions(&questions, &passed, passing, |places| places.ends);
        others = Some(found.iter().map(reading).collect());
        if !found.is_empty() {
            tables = found;
        }
    }
    let (_, places) = tables.swap_remove(0);
    // No answer has looked at a column without a name after the first of them.
    let has_no_name = |at: usize| names.get(at).is_some_and(|name| has_no_name(name));
    let is_unseen = |at: usize| at >= looked_at && has_no_name(at) && places.finds(at);
    let others = match places.ends.into_iter().any(is_unseen) {
        true => Some(Vec::new()),
        false => others,
    };
    // One name alone, before or among blank cells, is a title of more columns.
    let is_blank = |at: usize| names.get(at).is_some_and(|name| name.trim().is_empty());
    let blanks = (0..names.len()).filter(|&at| is_blank(at)).count();
    let finds_blank = places
        .ends
        .into_iter()
        .any(|at| is_blank(at) && places.finds(at));
    if blanks > 1 && names.len() - blanks < 2 && finds_blank {
        return Err(TextError::NoColumnLeft(names.len()));
    }
    let last = places.ends.into_iter().max().unwrap_or_default();
    empty.retain(|&at| at < last && !places.is_used(at) && !places.are_said());
    let is_passed = names_rows && is_read && !places.is_used(0);
    Ok(Answer {
        row_names: is_passed.then(|| columns[0].row_names()),
        if_last: None,
        others,
        nameless: None,
        empty,
        passed: (nameless.into_iter())
            .filter(|at| !places.ends.contains(at))
            .collect(),
        places,
    })
}

/// Whether the column `at` seldom has nodes, by the names or by its values. The first of the `names`
/// is of the column `first`.
fn seldom_has_nodes(
    (names, first): (&[String], usize),
    head: nameless::Head<'_>,
    at: usize,
) -> bool {
    let name = |at: usize| Some(names.get(at.checked_sub(first)?)?.as_str());
    is_of_no_nodes(name, at) || head.no_node(at).is_some()
}

/// The columns by `answer`, where an end that only its place says may be none: the two tables that
/// the text may be are then the answer ([`nameless::of_doubtful`]). `head` has every row, and `names`
/// are those of a header.
fn doubt(
    head: nameless::Head<'_>,
    names: &[String],
    columns: usize,
    direction: Option<Direction>,
    answer: &mut Answer,
    places: &FindPlaces<'_>,
) -> Option<Doubt> {
    // The position of a name in a line that lacks the first one.
    let shift = usize::from(answer.nameless == Some(Nameless::Rows));
    let name = |at: usize| at.checked_sub(shift).and_then(|at| names.get(at));
    let found = &answer.places;
    if answer.others.is_some() || found.name_direction {
        return None;
    }
    let called = |at: usize| {
        name(at)
            .filter(|name| !name.trim().is_empty() && name.len() <= MAX_NAME_BYTES)
            .cloned()
            .unwrap_or_else(|| format!("column {}", at + 1))
    };
    // After the first two columns an arrow says nothing beside a number: `TP53 d1 < 0.05`.
    let has_nodes = |at: usize| head.no_node(at).is_none();
    let is_there = |arrow: &nameless::Arrow| {
        found.ends.contains(&arrow.at)
            || match arrow.is_alone {
                true => has_nodes(arrow.at - 1) && has_nodes(arrow.at + 1),
                false => head.delimiter.is_none(),
            }
    };
    let arrow = (head.arrow().filter(is_there)).filter(|_| found.asked == [None; 2]);
    if let Some(arrow) = arrow {
        let at = arrow.at;
        let with = |ends: [usize; 2]| Nameless::Ends {
            with: ends.to_vec(),
            without: Vec::new(),
        };
        let points = arrow.is_to_second.then_some(true);
        let directed = direction.map(|said| said.directed).or(points);
        let beside = arrow.is_alone.then(|| {
            let others = (0..columns).filter(|&other| other + 1 != at && other != at + 1);
            let places = places(answer.nameless.clone(), &others.collect::<Vec<_>>()).ok()?;
            let mut reading = places.reading(with(places.ends), direction);
            reading.directed = directed;
            Some(reading)
        });
        let by_place = found.reading(with(found.ends), direction);
        let readings: Vec<_> = beside.flatten().into_iter().chain([by_place]).collect();
        let text = arrow.text.as_bytes();
        return Some(Doubt {
            column: called(at),
            sign: NoEnd::Between {
                is_in_first_line: head.line.windows(text.len()).any(|part| part == text),
                arrow: arrow.text,
                instead: arrow.instead,
                directed,
            },
            names: ColumnNames::of_answers(names.iter().map(String::as_str), &readings),
            readings,
        });
    }
    let is_doubted = |at: usize| found.finds(at) && seldom_has_nodes((names, shift), head, at);
    let first = found.ends.into_iter().find(|&at| is_doubted(at))?;
    let mut doubtful: Vec<usize> = (0..columns.min(COLUMNS)).collect();
    doubtful.retain(|&at| {
        !found.asks_for(at)
            && !answer.passed.contains(&at)
            && seldom_has_nodes((names, shift), head, at)
    });
    let is_left = |at: &usize| {
        !answer.passed.contains(at) && (found.ends.contains(at) || !found.asks_for(*at))
    };
    // Columns with values that are passed over for their blank names, but not by the list.
    let is_unsaid = |at: &&usize| {
        !(**at == 0 && answer.row_names.is_some()) && !head.column(**at).has_no_value()
    };
    let unsaid: Vec<usize> = answer.passed.iter().filter(is_unsaid).copied().collect();
    let is_only = unsaid.is_empty() && (0..columns).filter(is_left).count() == 2;
    let passing = |passed: &[usize]| places(answer.nameless.clone(), passed);
    let read = passing(&answer.passed).ok()?;
    let tables = nameless::of_doubtful(
        read,
        [&doubtful, &answer.passed],
        is_only,
        passing,
        |places| places.ends,
    )
    .err()?;
    let reading =
        |(nameless, places): &(Nameless, Places)| places.reading(nameless.clone(), direction);
    // Two options say all that they count on where no such column is before an end of one.
    let is_said = tables.len() > 1
        && (tables.iter().flat_map(|(_, places)| places.ends))
            .all(|end| unsaid.iter().all(|&at| end < at));
    let readings = match is_said || unsaid.is_empty() {
        true => tables.iter().map(reading).collect(),
        false => Vec::new(),
    };
    let (_, places) = tables.into_iter().next()?;
    answer.places = places;
    let text = |value: &[u8]| String::from_utf8_lossy(value).into_owned();
    Some(Doubt {
        column: called(first),
        sign: match head.no_node(first) {
            Some(value) => NoEnd::Value(text(value)),
            None => NoEnd::Name,
        },
        names: ColumnNames::of_answers(names.iter().map(String::as_str), &readings),
        readings,
    })
}

/// Where the columns that are asked for are, and the two ends.
struct Places {
    ends: [usize; 2],
    /// Which of the two were asked for.
    asked: [Option<usize>; 2],
    weight: Option<usize>,
    time: Option<usize>,
    types: Option<[usize; 2]>,
    extra: Vec<usize>,
    /// Whether the names of the ends say a direction.
    name_direction: bool,
    /// [`Reading::node_types`].
    node_types: Option<[String; 2]>,
}

impl Places {
    /// Those that `options` ask for in a table of `columns` columns with these `names`, where there
    /// is a header; the ends are none of those `passed` over.
    fn of<'n>(
        options: &TextOptions,
        names: Option<impl Iterator<Item = &'n str> + Clone>,
        columns: usize,
        passed: &[usize],
    ) -> Result<Self, TextError> {
        let resolve = |asked: &String| resolve(asked, names.clone(), columns);
        let optional = |asked: &Option<String>| asked.as_ref().map(resolve).transpose();
        let mut asked = [optional(&options.source)?, optional(&options.target)?];
        let (weight, time) = (optional(&options.weight)?, optional(&options.time)?);
        let types = options.types.as_ref();
        let types =
            types.map(|[source, target]| Ok::<_, TextError>([resolve(source)?, resolve(target)?]));
        let types = types.transpose()?;
        let extra = (options.extra.iter().map(resolve)).collect::<Result<Vec<_>, _>>()?;
        let given = names.into_iter().flatten();
        let is_other = |at| [weight, time].contains(&Some(at)) || extra.contains(&at);
        let has_other_role = |at| is_other(at) || types.is_some_and(|types| types.contains(&at));
        if let Some(types) = options.node_types.as_ref().filter(|_| asked == [None; 2])
            && let Some(ends) = ends_of_types(types, has_other_role, given.clone())
        {
            asked = ends.map(Some);
        }
        let ends = source_and_target(asked, has_other_role, passed, given.clone());
        if let Some(at) = ends.into_iter().find(|&at| at >= columns) {
            return Err(match columns {
                0 | 1 => TextError::BeyondColumns {
                    position: at + 1,
                    columns,
                },
                _ => TextError::NoColumnLeft(columns),
            });
        }
        let types = types.or_else(|| {
            let found = types_before(ends, given.clone()).filter(|_| options.node_types.is_none());
            found.filter(|types| !types.iter().any(|&at| is_other(at)))
        });
        let of_ends = ends.map(|at| given.clone().nth(at));
        let is_asked = [options.source.is_some(), options.target.is_some()];
        let node_types = match &options.node_types {
            Some(names) => Some(types_in_order(
                names,
                (ends, [weight, time]),
                given.clone(),
                is_asked,
            )),
            None => types_by_role(of_ends.map(Option::unwrap_or_default)),
        };
        let names = of_ends[0].zip(of_ends[1]);
        Ok(Self {
            ends,
            asked,
            weight,
            time,
            types,
            extra,
            name_direction: names.is_some_and(|(source, target)| say_direction(source, target)),
            node_types,
        })
    }

    /// Whether the names or the caller say the two ends.
    fn are_said(&self) -> bool {
        self.name_direction || self.asked.iter().all(Option::is_some)
    }

    /// Whether the column `at` is an end that was not asked for.
    fn finds(&self, at: usize) -> bool {
        self.ends.contains(&at) && !self.asked.contains(&Some(at))
    }

    /// The table with these columns, by the answer `nameless`; `direction` is what a comment says.
    fn reading(&self, nameless: Nameless, direction: Option<Direction>) -> Reading {
        let directed = direction.map(|direction| direction.directed);
        Reading {
            nameless,
            source: self.ends[0],
            target: self.ends[1],
            weight: self.weight,
            time: self.time,
            directed: directed.or(self.name_direction.then_some(true)),
            node_types: self.node_types.clone(),
            types: self.types,
        }
    }

    /// Whether the caller asked for the column `at`, as an end or as what else it holds.
    fn asks_for(&self, at: usize) -> bool {
        let asked = [self.asked[0], self.asked[1], self.weight, self.time];
        let is_of_types = self.types.is_some_and(|types| types.contains(&at));
        asked.contains(&Some(at)) || is_of_types || self.extra.contains(&at)
    }

    fn is_used(&self, at: usize) -> bool {
        self.ends.contains(&at) || self.asks_for(at)
    }
}

/// The column that `asked` names, in a text of `columns` columns with these `names`, where it has a
/// header.
fn resolve<'n>(
    asked: &str,
    names: Option<impl Iterator<Item = &'n str> + Clone>,
    columns: usize,
) -> Result<usize, TextError> {
    let given = names.clone().into_iter().flatten();
    column_at(asked, given, columns).map_err(|beyond| match (beyond, names) {
        (Some(position), _) => TextError::BeyondColumns { position, columns },
        (None, Some(names)) => TextError::UnknownColumn(UnknownColumn::of(asked, names)),
        (None, None) => TextError::NoHeader {
            name: asked.to_owned(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::Line;
    use super::nameless::{Head, Nameless, of_short};

    /// Where the two ends are of two types of node, that they are alike is no sign, for an answer
    /// or against one: whole numbers that count from 0 or 1 still number the rows, and names in
    /// quotes under a short first line do not. Whole numbers without order never do. The source of
    /// truth is the rule as `docs/spec/graph-semantics.md` § 2.3 says it.
    #[test]
    fn the_rows_are_numbered_by_a_count_alone_where_two_ends_alike_are_no_sign() {
        fn lines(text: &str) -> Vec<Line<'_>> {
            let lines = text.lines().map(str::as_bytes);
            let line = |text| Line {
                index: 0,
                text,
                end: 0,
            };
            lines.map(line).collect()
        }
        for two_types in [false, true] {
            let names_rows = |text: &str| {
                let lines = lines(text);
                let head = Head {
                    line: lines[0].text,
                    rows: &lines[1..],
                    delimiter: Some(b','),
                    two_types,
                };
                head.names_rows(head.column(0), false)
            };
            assert!(names_rows(",who,whom\n0,a,b\n1,b,c"));
            assert!(!names_rows(",who,whom\n12,a,b\n7,b,c"));

            let short = |text: &str| {
                let lines = lines(text);
                let head = Head {
                    line: lines[0].text,
                    rows: &lines[1..],
                    delimiter: None,
                    two_types,
                };
                of_short(head, false, [Some([1, 2]), Some([0, 1])])
            };
            let rows = (vec![Nameless::Rows], true);
            let either = (vec![Nameless::Rows, Nameless::Last], false);
            let by_count = "\"who\" \"whom\"\n\"1\" \"a\" \"b\"\n\"2\" \"b\" \"c\"";
            assert_eq!(short(by_count), rows);
            let by_name = "\"who\" \"whom\"\n\"x\" \"a\" \"b\"\n\"y\" \"b\" \"c\"";
            assert_eq!(short(by_name), if two_types { either } else { rows });
        }
    }
}
