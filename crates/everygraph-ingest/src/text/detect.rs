// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of a text, from its first lines after its head.

use super::format::Format;
use super::head::{DELIMITERS, Head, count};
use super::options::{column_at, column_name, position, source_and_target};
use super::output::leading_zero;
use super::parse::{Field, each_field, is_digits, is_empty, signed, starts_with_zero, unsigned};
use super::time::{Written, written};
use super::{
    Delimiter, Header, IdType, Layout, TextError, TextOptions, TimeUnit, Times, find, widen,
};
use crate::ids::{Detector, IdColumnType, Key, KeyKind};

/// Rows looked at for the layout, and to see whether the text is a table of edges.
const ROWS: usize = 100;

/// Header names that make the first line a header.
const KNOWN: [&str; 8] = [
    "from", "to", "source", "target", "src", "dst", "weight", "time",
];

pub(super) struct Detected {
    pub(super) layout: Layout,
    /// Where the first line after the header starts in the sample.
    pub(super) data: usize,
    /// The lines before it, with those of the head.
    pub(super) lines_before: u64,
    /// Where the first [`ROWS`] rows end in the sample.
    pub(super) rows_end: usize,
}

/// A line of the sample: its place there, from 0, and its text.
type Line<'a> = (usize, &'a [u8]);

/// The bytes of `sample`, the start of a text, that are whole lines: all of them when the
/// text is `complete`.
fn whole_lines(sample: &[u8], complete: bool) -> &[u8] {
    let end = sample
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |k| k + 1);
    &sample[..if complete { sample.len() } else { end }]
}

/// Whether `sample`, the start of a longer text after its head, holds two whole lines that
/// may hold rows: a header and a row, or two rows.
pub(super) fn holds_a_row(sample: &[u8]) -> bool {
    whole_lines(sample, false)
        .split(|&b| b == b'\n')
        .filter(|line| !is_empty(line.trim_ascii_end(), None))
        .nth(1)
        .is_some()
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
    hold: &mut dyn FnMut(u64) -> Result<(), TextError>,
) -> Result<Detected, TextError> {
    if head.carriage_returns {
        return Err(TextError::Format(Format::CarriageReturns, head.compression));
    }
    if sample.is_empty() {
        return Err(TextError::Empty(head.comments(None, None)));
    }
    // One `\r` may end a last line that lacks its `\n`.
    if !sample.contains(&b'\n') && sample[..sample.len() - 1].contains(&b'\r') {
        return Err(TextError::Format(Format::CarriageReturns, head.compression));
    }
    let whole = whole_lines(sample, complete);
    if whole.is_empty() {
        return Err(TextError::FirstLineTooLong {
            line: head.lines + 1,
            limit: sample.len() - 1,
        });
    }
    // The lines that hold a header or a row, and where the one after each starts.
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(ROWS + 1);
    let mut ends = Vec::with_capacity(ROWS + 1);
    let (mut at, mut index) = (0, 0);
    while at < whole.len() && lines.len() <= ROWS {
        let end = find(b'\n', &whole[at..]).map_or(whole.len(), |k| at + k);
        let text = &whole[at..end];
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        at = (end + 1).min(whole.len());
        if !is_empty(text, None) {
            lines.push((index, text));
            ends.push(at);
        }
        index += 1;
    }

    let delimiter = match options.delimiter {
        Delimiter::Auto => guess_delimiter(&lines),
        Delimiter::Byte(d) => Some(d),
        Delimiter::Whitespace => None,
    };
    let only = complete && lines.len() == 1;
    let has_header = !lines.is_empty()
        && match options.header {
            Header::Present => true,
            Header::Absent => false,
            Header::Auto => is_header(&lines, delimiter, only, options),
        };
    let header = has_header
        .then(|| names(lines[0].1, delimiter, hold))
        .transpose()?;
    let end = (ROWS + usize::from(has_header)).min(lines.len());
    let rows = Rows {
        lines: &lines[usize::from(has_header)..end],
        delimiter,
    };
    // The first row that is not malformed says how many fields every row has.
    let columns = match &header {
        Some(names) => names.len(),
        None => (rows.lines.iter().find_map(|line| count(line.1, delimiter))).unwrap_or(2),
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
    let (ids, ids_note) = match options.ids {
        IdType::Auto => match rows.guess_ids(ids_at) {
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
    let direction = head.direction;
    let mut layout = Layout {
        compression: head.compression,
        delimiter: delimiter.map_or(Delimiter::Whitespace, Delimiter::Byte),
        comments: head.comments(delimiter, (!rows.lines.is_empty()).then_some(columns)),
        direction,
        header,
        columns,
        source: ids_at[0],
        target: ids_at[1],
        weight,
        time,
        times: None,
        kind,
        extra,
        ids,
        ids_asked: options.ids != IdType::Auto,
        ids_note,
        one_set: false,
        digits,
        on_invalid: options.on_invalid,
        nodes: None,
    };
    layout.one_set =
        !layout.names_direction() && digits.is_none() && rows.may_share_ids(ids_at, ids);
    if let Some(at) = time {
        let times = rows.times(at, options.time_unit);
        layout.times = Some(times.map_err(|fault| match fault {
            Some((index, value)) => TextError::FractionOfTime {
                column: layout.column_name(at),
                line: head_lines + widen(index) + 1,
                value: String::from_utf8_lossy(value).into_owned(),
                layout: Box::new(layout.clone()),
            },
            None => TextError::UnitOfDates {
                column: layout.column_name(at),
            },
        })?);
    }
    Ok(Detected {
        layout,
        data: if has_header { ends[0] } else { 0 },
        lines_before: head_lines + u64::from(has_header),
        rows_end: if end == 0 { 0 } else { ends[end - 1] },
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
        for &(_, line) in self.lines {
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

    /// The type of the identifiers of the columns `ids`, and why it is text when each of them
    /// is a decimal integer.
    fn guess_ids(self, ids: [usize; 2]) -> (IdType, Option<String>) {
        let (mut all_unsigned, mut all_signed, mut all_integers) = (true, true, true);
        let mut zero = None;
        self.each(ids, |_, id| {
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

    /// How the column `at` of times is read, by the first of them, when `unit` was given or
    /// not.
    ///
    /// # Errors
    ///
    /// The place and the value of the first number with a fraction, which needs a unit;
    /// `None` for dates, which take none.
    fn times(self, at: usize, unit: Option<TimeUnit>) -> Result<Times, Option<(usize, &'a [u8])>> {
        let (mut first, mut fraction) = (None, None);
        for line in self.lines {
            let one = Rows {
                lines: std::slice::from_ref(line),
                ..self
            };
            one.each([at], |_, value| {
                let form = written(value);
                first = first.or(form);
                if form == Some(Written::Fraction) {
                    fraction.get_or_insert((line.0, value));
                }
            });
        }
        match (first, unit) {
            (Some(Written::Date), None) => Ok(Times::Dates),
            (Some(Written::Date), Some(_)) => Err(None),
            (_, Some(unit)) => Ok(Times::Since1970(unit)),
            (_, None) => fraction.map_or(Ok(Times::Numbers), |found| Err(Some(found))),
        }
    }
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
        let text: Vec<u8> = f.unescaped(line).collect();
        let mut name = String::from_utf8_lossy(&text).into_owned();
        name.shrink_to_fit();
        names.push(name);
    });
    Ok(names)
}

/// The first of tab, comma, semicolon and `|` that gives the first line that is not
/// malformed two fields or more, and more than half of the lines as many. Not all of them: a
/// malformed row must be reported, not change the delimiter. Else blanks (`None`), unless
/// they give that line one field: then the first delimiter that gives it and more than half
/// of the lines two fields or more, whatever their numbers, as in a list of neighbours.
fn guess_delimiter(lines: &[Line<'_>]) -> Option<u8> {
    let counts = |d| lines.iter().filter_map(move |(_, line)| count(line, d));
    let first = |d| counts(d).next().unwrap_or(0);
    let most = |d, such: &dyn Fn(usize) -> bool| {
        first(d) > 1 && 2 * counts(d).filter(|&c| such(c)).count() > lines.len()
    };
    let mut marks = DELIMITERS.into_iter().filter(Option::is_some);
    (marks.clone().find(|&d| most(d, &|c| c == first(d))))
        .or_else(|| marks.find(|&d| first(None) == 1 && most(d, &|c| c > 1)))
        .flatten()
}

/// Whether the first of `lines` is a header, as [`Header::Auto`] says; `only` when it is the
/// only line of the text.
fn is_header(lines: &[Line<'_>], delimiter: Option<u8>, only: bool, options: &TextOptions) -> bool {
    let first = lines[0].1;
    let any = |test: &dyn Fn(&[u8]) -> bool| {
        let mut any = false;
        fields(first, delimiter, |f| any |= test(f.value(first)));
        any
    };
    let same = |value: &[u8], name: &str| value.eq_ignore_ascii_case(name.as_bytes());
    let holds = |name: &str| any(&|value| same(value, name));
    if KNOWN.into_iter().any(holds) {
        return true;
    }
    // A position names no column.
    let columns = count(first, delimiter).unwrap_or(usize::MAX);
    let asked = [
        &options.source,
        &options.target,
        &options.weight,
        &options.time,
        &options.kind,
    ];
    let mut named = (asked.into_iter().flatten().chain(&options.extra))
        .map(String::as_str)
        .filter(|name| position(name).is_none_or(|p| p > columns));
    if only {
        return named.any(holds);
    }
    // Its fields are exactly the names asked for, or one of them is not a number. Any other
    // line of numbers is a row, as in a text without a header; a line of words may be
    // either, and is taken as a header so that a name it lacks is refused with the names it
    // has.
    let exactly =
        || named.clone().all(holds) && !any(&|value| !named.clone().any(|name| same(value, name)));
    if named.clone().next().is_some() && (any(&|value| !is_number(value)) || exactly()) {
        return true;
    }
    let digit = |line: &[u8]| line.iter().any(u8::is_ascii_digit);
    !digit(first) && lines.len() > 1 && lines[1..].iter().all(|(_, line)| digit(line))
}

/// Whether a field is a number, or a hexadecimal one after `0x`.
fn is_number(field: &[u8]) -> bool {
    let hex = field
        .strip_prefix(b"0x")
        .or_else(|| field.strip_prefix(b"0X"))
        .is_some_and(|h| !h.is_empty() && h.iter().all(u8::is_ascii_hexdigit));
    hex || std::str::from_utf8(field).is_ok_and(|t| t.trim().parse::<f64>().is_ok())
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
