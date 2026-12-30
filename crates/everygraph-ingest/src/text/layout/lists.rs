// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A list of neighbours in one cell, which is read as one node, and said.

use super::grid::Body;
use crate::text::parse::{EXCERPT, is_blank, is_digits};

/// The brackets that a program writes a list in.
const BRACKETS: [[u8; 2]; 3] = [*b"[]", *b"{}", *b"()"];

/// The text inside the brackets of `value`, where it is all between two of a kind.
fn inside(value: &[u8]) -> Option<&[u8]> {
    match value {
        [open, inner @ .., close] if BRACKETS.contains(&[*open, *close]) => Some(inner),
        _ => None,
    }
}

/// The parts of `value` between semicolons, else between commas: `carla` and `dan` of `carla;dan`.
/// None where it has one part.
pub(super) fn parts(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    let value = inside(value).unwrap_or(value);
    let mark = (*b";,").into_iter().find(|mark| value.contains(mark));
    let parts = mark.map(|mark| value.split(move |&b| b == mark));
    (parts.into_iter().flatten())
        .map(|part| part.trim_ascii().trim_prefix(b"'").trim_suffix(b"'"))
        .filter(|part| !part.is_empty())
}

/// How many integers `value` is a list of: `1,2,3`, `1; 2`, `1 2 3`, `[1, 2]`. `None` for no list, and
/// for `1,234,567`, which may be one number.
fn integers(value: &[u8]) -> Option<usize> {
    let value = inside(value).unwrap_or(value);
    let (mut numbers, mut of_three) = (0, true);
    let parts = value.split(|b| matches!(b, b',' | b';' | b' '));
    for number in parts.filter(|part| !part.is_empty()) {
        if !is_digits(number) {
            return None;
        }
        of_three &= numbers == 0 || number.len() == 3;
        numbers += 1;
    }
    (numbers < 2 || !of_three).then_some(numbers)
}

/// That a list of neighbours is one node, where a column of `ids` has some.
pub(super) fn note(body: Body<'_, '_>, ids: &[usize]) -> Option<String> {
    let list = of_integers(body, ids).or_else(|| of_names(body, ids))?;
    let list = String::from_utf8_lossy(&list[..list.len().min(EXCERPT)]);
    Some(format!("{list} is one node, and no list of nodes"))
}

/// The first list of integers of a column where every identifier is such a list, or one integer.
fn of_integers<'a>(body: Body<'_, 'a>, ids: &[usize]) -> Option<&'a [u8]> {
    let is_list = |value: &[u8]| {
        // `1,2` may be a number and its decimals.
        let is_number = value.iter().all(|&b| b.is_ascii_digit() || b == b',');
        integers(value).is_some_and(|numbers| numbers > 2 || numbers == 2 && !is_number)
    };
    ids.iter().find_map(|&at| {
        let values = || body.values(at).map(|(_, value)| value);
        let first = values().find(|value| is_list(value))?;
        values()
            .all(|value| integers(value).is_some())
            .then_some(first)
    })
}

/// The first list of names: all between two brackets, or with a part that is a node by itself in
/// another row. `Rossi, Anna` is no list where no node is `Anna`.
fn of_names<'a>(body: Body<'_, 'a>, ids: &[usize]) -> Option<&'a [u8]> {
    let values = || {
        ids.iter()
            .flat_map(|&at| body.values(at))
            .map(|(_, value)| value)
    };
    let is_mark = |b: &u8| b.is_ascii_digit() || b.is_ascii_punctuation() || is_blank(*b);
    let is_list = |value: &&[u8]| parts(value).nth(1).is_some() && !value.iter().all(is_mark);
    let mut lists = values().filter(is_list).peekable();
    lists.peek()?;
    let mut nodes: Vec<&[u8]> = values().collect();
    nodes.sort_unstable();
    let is_node = |part: &[u8]| nodes.binary_search(&part).is_ok();
    lists.find(|list| inside(list).is_some() || parts(list).any(is_node))
}
