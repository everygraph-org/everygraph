// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the first line of a table is, a header or a row, and which columns the names of a
//! header make the source and the target.
//!
//! One list of names, [`DIRECTIONS`], says both. [`first_line`] is the one place where a line
//! is taken for a header; the table of its cases is there and in
//! `docs/spec/graph-semantics.md` § 2.3.

use std::iter::repeat;

use super::head::count;
use super::options::{FirstLine, has_no_name};
use super::parse::each_field;

/// The names, in any case, of a source and a target column that say a direction. Those of the
/// first [`PREFIXES`] pairs may go on: `from_account` and `to_account`.
const DIRECTIONS: [(&str, &str); 11] = [
    ("from", "to"),
    ("source", "target"),
    ("src", "dst"),
    ("sender", "receiver"),
    ("payer", "payee"),
    ("buyer", "seller"),
    ("citing", "cited"),
    ("origin", "destination"),
    ("follower", "followed"),
    ("caller", "callee"),
    ("parent", "child"),
];
const PREFIXES: usize = 3;

/// What `name` has after `word`, both in any case: nothing, or a rest that starts with a mark
/// between two words.
fn rest_of<'n>(name: &'n str, word: &str) -> Option<&'n str> {
    let (start, rest) = name.split_at_checked(word.len())?;
    let goes_on = rest.is_empty() || rest.starts_with(['_', '-', ' ', '.']);
    (start.eq_ignore_ascii_case(word) && goes_on).then_some(rest)
}

/// Whether two columns of these names say a direction, from the source to the target.
pub(super) fn say_direction(source: &str, target: &str) -> bool {
    DIRECTIONS.iter().enumerate().any(|(k, &(from, to))| {
        let rests = rest_of(source, from).zip(rest_of(target, to));
        rests.is_some_and(|(a, b)| a.eq_ignore_ascii_case(b) && (a.is_empty() || k < PREFIXES))
    })
}

/// The pairs of columns of these `names` that say a direction, in the order of [`DIRECTIONS`],
/// the exact names first.
fn pairs<'n>(
    names: impl Iterator<Item = &'n str> + Clone,
) -> impl Iterator<Item = [usize; 2]> + Clone {
    let named = names.clone();
    let named = move |name: &str| named.clone().position(|n| n.eq_ignore_ascii_case(name));
    let longer = move |(from, to): (&'static str, &'static str)| {
        let columns = names.clone();
        (names.clone().enumerate())
            .filter_map(move |(at, name)| {
                Some((at, rest_of(name, from).filter(|r| !r.is_empty())?))
            })
            .filter_map(move |(at, rest)| {
                let same =
                    |name: &str| rest_of(name, to).is_some_and(|r| r.eq_ignore_ascii_case(rest));
                Some([at, columns.clone().position(same)?])
            })
    };
    (DIRECTIONS.into_iter())
        .filter_map(move |(from, to)| Some([named(from)?, named(to)?]))
        .chain(DIRECTIONS.into_iter().take(PREFIXES).flat_map(longer))
}

/// Where the source and the target columns are, `asked` being those asked for: at a pair of
/// columns whose `names` say a direction, the one that holds a column asked for before another,
/// else the first two that have a name. A column that was not asked for is never the one that
/// was: it is then the other of the pair. Nor is it one that `has_other_role`, or one that a
/// header leaves without a name, as pandas does with the index that it writes first. An end for
/// which no column is left is past the last column, and the opening is refused.
pub(crate) fn source_and_target<'n>(
    asked: [Option<usize>; 2],
    has_other_role: impl Fn(usize) -> bool,
    names: impl Iterator<Item = &'n str> + Clone,
) -> [usize; 2] {
    let is_asked = |at: &usize| asked.contains(&Some(*at));
    let free = |at: &usize| is_asked(at) || !has_other_role(*at);
    let mut pairs = pairs(names.clone()).filter(|pair| pair.iter().all(free));
    let [source, target] = (pairs.clone().find(|pair| pair.iter().any(is_asked)))
        .or_else(|| pairs.next())
        .unwrap_or_else(|| {
            let nameless = names.clone().map(has_no_name).chain(repeat(false));
            let mut columns = (0..)
                .zip(nameless)
                .filter(|(at, nameless)| is_asked(at) || !nameless && free(at));
            std::array::from_fn(|_| columns.next().expect("the columns are without end").0)
        });
    let or = |asked: Option<usize>, own, other, taken| {
        asked.unwrap_or(if taken == Some(own) { other } else { own })
    };
    [
        or(asked[0], source, target, asked[1]),
        or(asked[1], target, source, asked[0]),
    ]
}

/// What the first of the records `lines` is, whether a header and how that is known, the fields
/// separated by `delimiter`; `only` when the text has no other. `named` holds the names of the
/// columns asked for, and `ends` the places of the source and the target when there is no
/// header. The first case that holds decides:
///
/// 1. It has a name that says a role or a direction, or it is made of the names asked for: a
///    header.
/// 2. It is the only line, or its quotes are out of place: a row.
/// 3. It has a figure, a number or a date: a row.
/// 4. One of its ends is an end of a row too: a row.
/// 5. It has a word in a column where every row has a figure, or no digit where every row has
///    one: a header.
/// 6. An end of it has a digit where that end of a row has one, as in `user1`: a row.
/// 7. Else its words do not say it: a header where a mark separates the fields, which is what a
///    program writes, and a row where blanks do, which is what a person writes.
pub(super) fn first_line<'a>(
    mut lines: impl Iterator<Item = &'a [u8]>,
    delimiter: Option<u8>,
    only: bool,
    named: &[&str],
    ends: [usize; 2],
) -> (bool, FirstLine) {
    let line = lines.next().unwrap_or_default();
    let first = fields_of(line, delimiter);
    if has_known_name(&first) || is_named(&first, only, named) {
        return (true, FirstLine::Sure);
    }
    if first.iter().any(|value| is_figure(value)) {
        return (false, FirstLine::Sure);
    }
    if only || count(line, delimiter).is_none() {
        return (false, FirstLine::Guessed);
    }
    let digit = |value: &[u8]| value.iter().any(u8::is_ascii_digit);
    let (mut end_again, mut every_digit) = (false, true);
    // Of each column: whether every row has a figure, some row one, and an end a digit.
    let mut figures = vec![(true, false); first.len()];
    let mut end_digit = false;
    for line in lines {
        every_digit &= digit(line);
        for (at, value) in fields_of(line, delimiter).iter().enumerate() {
            if ends.contains(&at) && !value.is_empty() {
                let is_first = |&end: &usize| first.get(end).is_some_and(|name| name == value);
                end_again |= ends.iter().any(is_first);
                end_digit |= digit(value) && first.get(at).is_some_and(|name| digit(name));
            }
            if let Some((every, some)) = figures.get_mut(at).filter(|_| !value.is_empty()) {
                *every &= is_figure(value);
                *some = true;
            }
        }
    }
    let words_over_figures = (first.iter().zip(&figures))
        .any(|(name, &(every, some))| every && some && !name.is_empty());
    if end_again || end_digit && !words_over_figures {
        (false, FirstLine::Guessed)
    } else if words_over_figures || every_digit && !digit(line) {
        (true, FirstLine::Sure)
    } else {
        (delimiter.is_some(), FirstLine::Guessed)
    }
}

/// The columns that the first of `lines` names, and the place of the first that names every
/// one, when the lines before it are a title: they leave out all names but one, or two or more
/// beside that of the first column, which pandas leaves out for its index, and that line has a
/// word for each column.
pub(super) fn under_title<'a>(
    mut lines: impl Iterator<Item = &'a [u8]>,
    delimiter: Option<u8>,
) -> Option<(usize, usize)> {
    let has = |fields: &[&[u8]]| fields.iter().filter(|value| !value.is_empty()).count();
    let first = fields_of(lines.next()?, delimiter);
    let named = has(&first);
    if first.len() < 2
        || has_known_name(&first)
        || !(named == 1 || has(first.get(1..)?) + 2 < first.len())
    {
        return None;
    }
    let (at, line) = (1..).zip(lines).find(|(_, line)| {
        let fields = fields_of(line, delimiter);
        has(&fields) == fields.len()
    })?;
    let words = fields_of(line, delimiter);
    let is_header = words.len() == first.len() && !words.iter().any(|value| is_figure(value));
    is_header.then_some((named, at))
}

/// The columns that are looked at, whose memory no ledger holds.
const COLUMNS: usize = 128;

/// The first [`COLUMNS`] fields of `line`, those before the fault of a malformed one.
fn fields_of(line: &[u8], delimiter: Option<u8>) -> Vec<&[u8]> {
    let fields = count(line, delimiter).unwrap_or(COLUMNS);
    let mut fields = Vec::with_capacity(fields.min(COLUMNS));
    let _ = each_field(line, delimiter, |field| {
        if fields.len() < COLUMNS {
            fields.push(field.value(line));
        }
    });
    fields
}

/// Whether a field of the line `first` is a name that no value is: `weight`, or a name of the
/// three pairs that programs write. Another pair of [`DIRECTIONS`] is one when it is whole:
/// `child` alone is a word.
fn has_known_name(first: &[&[u8]]) -> bool {
    let alone = DIRECTIONS[..PREFIXES]
        .iter()
        .flat_map(|&(from, to)| [from, to]);
    let mut alone = alone.chain(["weight", "time"]);
    let has = |name: &str| {
        first
            .iter()
            .any(|v| v.eq_ignore_ascii_case(name.as_bytes()))
    };
    let text = first
        .iter()
        .map(|v| std::str::from_utf8(v).unwrap_or_default());
    alone.any(has) || pairs(text).next().is_some()
}

/// Whether the line `first` is made of the names `named`: it has one of them, when it is the
/// `only` line; else its fields are exactly these, or one of them is not a number. Any other line
/// of numbers is a row, as in a text without a header; a line of words may be either, and is
/// taken as a header so that a name it lacks is refused with the names it has.
fn is_named(first: &[&[u8]], only: bool, named: &[&str]) -> bool {
    let same = |value: &[u8], name: &str| value.eq_ignore_ascii_case(name.as_bytes());
    let holds = |name: &&str| first.iter().any(|value| same(value, name));
    if only {
        return named.iter().any(holds);
    }
    let is_one = |value: &&[u8]| named.iter().any(|name| same(value, name));
    !named.is_empty()
        && (first.iter().any(|value| !is_number(value))
            || named.iter().all(holds) && first.iter().all(is_one))
}

/// Whether a value is a figure and no name: a number, a date, an amount with its mark.
fn is_figure(value: &[u8]) -> bool {
    let letters = value.iter().any(u8::is_ascii_alphabetic);
    value.iter().any(u8::is_ascii_digit) && (!letters || is_number(value))
}

/// Whether a field is a number, or a hexadecimal one after `0x`.
fn is_number(field: &[u8]) -> bool {
    let hex = field
        .strip_prefix(b"0x")
        .or_else(|| field.strip_prefix(b"0X"))
        .is_some_and(|h| !h.is_empty() && h.iter().all(u8::is_ascii_hexdigit));
    hex || std::str::from_utf8(field).is_ok_and(|t| t.trim().parse::<f64>().is_ok())
}
