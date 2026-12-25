// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of an input, from its first bytes.

use super::output::leading_zero;
use super::parse::{Field, each_field, is_digits, is_skippable, signed, unsigned};
use super::{
    ColumnSelector, Compression, Delimiter, Header, IdType, Layout, ProblemKind, TextError,
    TextOptions, find, widen,
};

/// Lines looked at for the delimiter, the header and the id type.
const LINES: usize = 100;

/// Header names that make the first line a header.
const KNOWN: [&str; 8] = [
    "from", "to", "source", "target", "src", "dst", "weight", "time",
];

pub(super) struct Detected {
    pub(super) layout: Layout,
    /// Offset of the first line after the header (after a byte-order mark if none).
    pub(super) data_start: u64,
    pub(super) lines_before: u64,
}

/// Whether `sample`, the first bytes of a longer text, holds two whole lines that may
/// hold rows: a header and a row, or two rows.
pub(super) fn holds_a_row(sample: &[u8], comments: &[u8]) -> bool {
    let body = sample.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(sample);
    let usable = body.iter().rposition(|&b| b == b'\n').map_or(0, |k| k + 1);
    body[..usable]
        .split(|&b| b == b'\n')
        .filter(|line| !is_skippable(line, comments))
        .nth(1)
        .is_some()
}

/// The words of a line, without the blanks and the line end around them.
fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty())
}

/// Whether `first`, the first line of a text, is the banner of a Matrix Market file: its
/// first word is `%%MatrixMarket`, in any case.
fn matrix_market(first: &[u8]) -> bool {
    let banner = |word: &[u8]| word.eq_ignore_ascii_case(b"%%MatrixMarket");
    words(first).next().is_some_and(banner)
}

/// Whether `first`, the first line of a text, declares two kinds of node as KONECT does:
/// `% bip`, in any case, then at most a word, the kind of its weights. With more words it
/// is a comment.
fn declares_two_kinds(first: &[u8]) -> bool {
    let Some(rest) = first.trim_ascii_start().strip_prefix(b"%") else {
        return false;
    };
    let mut words = words(rest);
    let bip = |word: &[u8]| word.eq_ignore_ascii_case(b"bip");
    words.next().is_some_and(bip) && words.count() <= 1
}

/// Of the columns `source` and `target` of a file of two kinds of node, the one that has
/// digits only, when a prefix tells the two apart: every row has only digits there, and
/// none has only digits in the other. An empty field says nothing of its column.
fn column_of_digits(
    rows: &[(usize, &[u8])],
    delimiter: Option<u8>,
    source: usize,
    target: usize,
) -> Option<usize> {
    let columns = [source, target];
    let (mut every, mut some) = ([true; 2], [false; 2]);
    for (_, line) in rows {
        let mut at = 0;
        fields(line, delimiter, |f| {
            for k in 0..2 {
                let id = f.value(line);
                if at == columns[k] && !id.is_empty() {
                    let digits = is_digits(id);
                    every[k] &= digits;
                    some[k] |= digits;
                }
            }
            at += 1;
        });
    }
    (0..2)
        .find(|&k| every[k] && some[k] && !some[1 - k])
        .map(|k| columns[k])
}

/// Settles the layout from `sample`, the first bytes of the decompressed text
/// (`complete` if it is all of it), unless its first line says that it is no edge list.
/// The names of a header are made once `hold` has taken the most bytes they hold.
pub(super) fn detect(
    sample: &[u8],
    complete: bool,
    options: &TextOptions,
    hold: &mut dyn FnMut(u64) -> Result<(), TextError>,
) -> Result<Detected, TextError> {
    let bom = if sample.starts_with(b"\xEF\xBB\xBF") {
        3
    } else {
        0
    };
    let body = &sample[bom..];
    let first = &body[..find(b'\n', body).unwrap_or(body.len())];
    if matrix_market(first) {
        return Err(TextError::MatrixMarket);
    }
    let usable = if complete {
        body.len()
    } else {
        body.iter().rposition(|&b| b == b'\n').map_or(0, |k| k + 1)
    };
    // (index of the line, its text) for the first lines that may hold a row, and where
    // the line after the first of them starts.
    let mut content: Vec<(usize, &[u8])> = Vec::with_capacity(LINES);
    let mut after_first = 0;
    let (mut at, mut index) = (0, 0);
    while at < usable && content.len() < LINES {
        let end = find(b'\n', &body[at..usable]).map_or(usable, |k| at + k);
        let text = &body[at..end];
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        if !is_skippable(text, &options.comments) {
            if content.is_empty() {
                after_first = (end + 1).min(usable);
            }
            content.push((index, text));
        }
        index += 1;
        at = end + 1;
    }

    let delimiter = match options.delimiter {
        Delimiter::Auto => guess_delimiter(&content),
        given => given,
    };
    let byte = match delimiter {
        Delimiter::Byte(d) => Some(d),
        Delimiter::Auto | Delimiter::Whitespace => None,
    };
    let named = [
        &options.source,
        &options.target,
        &options.weight,
        &options.time,
        &options.kind,
    ]
    .into_iter()
    .flatten()
    .chain(&options.extra)
    .filter_map(|c| match c {
        ColumnSelector::Name(name) => Some(name.as_str()),
        ColumnSelector::Index(_) => None,
    })
    .collect::<Vec<_>>();
    let has_header = !content.is_empty()
        && match options.header {
            Header::Present => true,
            Header::Absent => false,
            Header::Auto => {
                looks_like_header(&content, byte)
                    || (!named.is_empty() && names_columns(content[0].1, byte, &named))
            }
        };
    let (header, data_start, lines_before, rows) = if has_header {
        let (index, text) = content[0];
        let names = names(text, byte, hold)?;
        (
            Some(names),
            bom + after_first,
            widen(index + 1),
            &content[1..],
        )
    } else {
        (None, bom, 0, &content[..])
    };

    let resolve = |column: &ColumnSelector| resolve(column, header.as_deref());
    let (source, target) = match (&options.source, &options.target) {
        (None, None) => default_pair(header.as_deref()),
        (source, target) => (
            source.clone().unwrap_or(ColumnSelector::Index(0)),
            target.clone().unwrap_or(ColumnSelector::Index(1)),
        ),
    };
    let (source, target) = (resolve(&source)?, resolve(&target)?);
    let digits = if declares_two_kinds(first) {
        let column = column_of_digits(rows, byte, source, target);
        Some(column.ok_or(TextError::TwoKinds)?)
    } else {
        None
    };
    let optional = |c: &Option<ColumnSelector>| c.as_ref().map(resolve).transpose();
    let weight = optional(&options.weight)?;
    let time = optional(&options.time)?;
    let kind = optional(&options.kind)?;
    let extra = options
        .extra
        .iter()
        .map(resolve)
        .collect::<Result<_, _>>()?;
    let (ids, ids_note) = match options.ids {
        IdType::Auto => match guess_ids(rows, byte, source, target) {
            // `-` is a prefix here: `-0` and `0` are two nodes.
            (IdType::Signed, _) if digits.is_some() => {
                let note = "the file declares two kinds of node";
                (IdType::String, Some(note.to_owned()))
            }
            guessed => guessed,
        },
        given => (given, None),
    };
    Ok(Detected {
        layout: Layout {
            compression: Compression::None,
            delimiter: byte.map_or(Delimiter::Whitespace, Delimiter::Byte),
            header,
            source,
            target,
            weight,
            time,
            kind,
            extra,
            ids,
            ids_note,
            digits,
        },
        data_start: widen(data_start),
        lines_before,
    })
}

/// Gives each field of `line` to `visit`. A malformed line still gives the fields
/// before the fault.
fn fields(line: &[u8], delimiter: Option<u8>, visit: impl FnMut(Field)) {
    let _ = each_field(line, delimiter, visit);
}

/// The names of the header `line`, once `hold` has taken what they hold at the most: a
/// `String` each and its text, up to 3 bytes for each byte read (a byte that is not
/// UTF-8 becomes U+FFFD); and while one is made, its text read as UTF-8 and then with
/// `""` as `"`, each in a `String` up to twice as long, before it is cut to its length.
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
        let mut name = String::from_utf8_lossy(f.value(line)).replace("\"\"", "\"");
        name.shrink_to_fit();
        names.push(name);
    });
    Ok(names)
}

/// The first of tab, comma, semicolon and `|` found on the first line and the same
/// number of times (outside quotes) on more than half of the lines, else whitespace.
/// Not all of them: a malformed row must be reported, not change the delimiter.
fn guess_delimiter(content: &[(usize, &[u8])]) -> Delimiter {
    let count = |line: &[u8], d: u8| {
        let mut quoted = false;
        line.iter()
            .filter(|&&b| {
                quoted ^= b == b'"';
                b == d && !quoted
            })
            .count()
    };
    b"\t,;|"
        .iter()
        .find(|&&d| {
            let mut counts = content.iter().map(|(_, line)| count(line, d));
            counts.next().is_some_and(|first| {
                first > 0 && 2 * (1 + counts.filter(|&c| c == first).count()) > content.len()
            })
        })
        .map_or(Delimiter::Whitespace, |&d| Delimiter::Byte(d))
}

fn looks_like_header(content: &[(usize, &[u8])], delimiter: Option<u8>) -> bool {
    let first = content[0].1;
    // No known name holds a quote: the field's bytes are compared as they are.
    let mut known = false;
    fields(first, delimiter, |field| {
        known |= KNOWN
            .iter()
            .any(|k| field.value(first).eq_ignore_ascii_case(k.as_bytes()));
    });
    let digit = |line: &[u8]| line.iter().any(u8::is_ascii_digit);
    known || (!digit(first) && content.len() > 1 && content[1..].iter().all(|(_, l)| digit(l)))
}

/// Whether the first line names the columns `named` asks for: its fields are exactly
/// the names asked, or one of them is not a number. Any other first line of numbers is
/// data, as in a file with no header; a line of text may be either, and is taken as a
/// header so that a name it lacks is refused with the names it has.
fn names_columns(first: &[u8], delimiter: Option<u8>, named: &[&str]) -> bool {
    let number = |field: &[u8]| {
        let hex = field
            .strip_prefix(b"0x")
            .or_else(|| field.strip_prefix(b"0X"))
            .is_some_and(|h| !h.is_empty() && h.iter().all(u8::is_ascii_hexdigit));
        hex || std::str::from_utf8(field).is_ok_and(|t| t.trim().parse::<f64>().is_ok())
    };
    let mut values = Vec::new();
    fields(first, delimiter, |f| values.push(f.value(first)));
    let same = |v: &[u8], name: &str| v.eq_ignore_ascii_case(name.as_bytes());
    let exactly = named.iter().all(|n| values.iter().any(|v| same(v, n)))
        && values.iter().all(|v| named.iter().any(|n| same(v, n)));
    exactly || values.iter().any(|v| !number(v))
}

fn resolve(column: &ColumnSelector, header: Option<&[String]>) -> Result<usize, TextError> {
    match (column, header) {
        (ColumnSelector::Index(index), Some(names)) if *index >= names.len() => {
            Err(TextError::BeyondHeader {
                index: *index,
                header: names.len(),
            })
        }
        (ColumnSelector::Index(index), _) => Ok(*index),
        (ColumnSelector::Name(name), None) => Err(TextError::NoHeader { name: name.clone() }),
        (ColumnSelector::Name(name), Some(names)) => names
            .iter()
            .position(|n| n == name)
            .or_else(|| names.iter().position(|n| n.eq_ignore_ascii_case(name)))
            .ok_or_else(|| TextError::UnknownColumn {
                name: name.clone(),
                header: names.to_vec(),
            }),
    }
}

/// `from`/`to` or `source`/`target` in the header, else the first two columns.
fn default_pair(header: Option<&[String]>) -> (ColumnSelector, ColumnSelector) {
    let position = |name: &str| header?.iter().position(|n| n.eq_ignore_ascii_case(name));
    let (s, t) = [("from", "to"), ("source", "target")]
        .into_iter()
        .find_map(|(s, t)| Some((position(s)?, position(t)?)))
        .unwrap_or((0, 1));
    (ColumnSelector::Index(s), ColumnSelector::Index(t))
}

/// The id type of the sources and targets of `rows`, and why it is text when each of them
/// is a decimal integer.
fn guess_ids(
    rows: &[(usize, &[u8])],
    delimiter: Option<u8>,
    source: usize,
    target: usize,
) -> (IdType, Option<String>) {
    let (mut all_unsigned, mut all_signed, mut all_integers) = (true, true, true);
    let mut zero = None;
    for (_, line) in rows {
        let mut at = 0;
        fields(line, delimiter, |f| {
            if at == source || at == target {
                let id = f.value(line);
                let (fits_u64, signed) = (unsigned(id).is_ok(), signed(id));
                all_unsigned &= fits_u64;
                all_signed &= signed.is_ok();
                if signed == Err(ProblemKind::LeadingZero) {
                    zero.get_or_insert_with(|| leading_zero(Some(id)));
                } else {
                    all_integers &= fits_u64 || signed.is_ok();
                }
            }
            at += 1;
        });
    }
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
