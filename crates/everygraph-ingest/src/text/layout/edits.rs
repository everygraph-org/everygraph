// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The changes of a file after which a call reads the two nodes beside an arrow.

use super::arrow::{Arrow, mark_after};
use super::mark::named;
use super::reading::{Call, Edit};
use super::table::Table;
use super::tried::{is_table, tried};
use super::{Held, Text};
use crate::text::{TextError, widen};

/// The changes of the file after which a call reads the two nodes beside `arrow`.
pub(super) fn edits_of(
    text: &Text<'_>,
    table: &Table<'_, '_>,
    arrow: &Arrow,
    held: &mut Held<'_>,
) -> Result<Vec<(Edit, Call)>, TextError> {
    let mut edits = arrow.instead.clone();
    if let Some(ends) = arrow.beside() {
        let marks = ends
            .into_iter()
            .filter_map(|at| Some((mark_after(table.body, at)?, at)));
        edits.extend(marks.map(|(mark, at)| (Edit::TakeOff(mark, at), ends)));
    }
    let mut found = Vec::new();
    for (edit, ends) in edits {
        let before = held.bytes();
        let edited = edited(table, arrow, &edit, held)?;
        let after = Text {
            sample: &edited,
            ..text.clone()
        };
        // The mark that separates its columns then.
        let mark = match &edit {
            Edit::InPlaceOfArrow(mark) | Edit::CutCells { mark, .. } => {
                Some(*mark).filter(|&mark| mark != b' ')
            }
            Edit::TakeOff(..) => table.body.grid.mark,
        };
        let wanted = (ends, mark, arrow.is_directed());
        if let Some(call) = call_after(&after, table, wanted, held)? {
            found.push((edit, call));
        }
        drop(edited);
        held.back_to(before)?;
    }
    Ok(found)
}

/// The first records of the text after the change `edit`.
fn edited(
    table: &Table<'_, '_>,
    arrow: &Arrow,
    edit: &Edit,
    held: &mut Held<'_>,
) -> Result<Vec<u8>, TextError> {
    let body = table.body;
    let rows = || body.grid.rows();
    // Two quotes and a mark for each arrow, and the end of each line.
    let most: usize = rows().map(|row| row.record.text.len() + 4).sum();
    held.take(widen(most))?;
    let mut bytes = Vec::with_capacity(most);
    for row in rows() {
        let line = row.record.text;
        let (cut, instead) = match edit {
            Edit::InPlaceOfArrow(mark) => (arrow.place_in(body, row), &[*mark][..]),
            Edit::CutCells { arrow, mark } => {
                let line = str::from_utf8(line).unwrap_or_default();
                let place = line.find(arrow).map(|from| from..from + arrow.len());
                (place, &[b'"', *mark, b'"'][..])
            }
            Edit::TakeOff(mark, at) => {
                let end = row.ends().nth(*at).filter(|&end| end > 0);
                let place = end.map(|end| end - 1..end);
                (place.filter(|at| line.get(at.start) == Some(mark)), &[][..])
            }
        };
        let (cut, instead) = cut.map_or((line.len()..line.len(), &[][..]), |cut| (cut, instead));
        bytes.extend_from_slice(&line[..cut.start]);
        bytes.extend_from_slice(instead);
        bytes.extend_from_slice(&line[cut.end..]);
        bytes.push(b'\n');
    }
    Ok(bytes)
}

/// The call that reads the columns `ends` of `text`, a text whose arrows are gone, by `mark`: its first
/// line may be an edge, or lack a name now.
fn call_after(
    text: &Text<'_>,
    table: &Table<'_, '_>,
    (ends, mark, is_directed): ([usize; 2], Option<u8>, bool),
    held: &mut Held<'_>,
) -> Result<Option<Call>, TextError> {
    let first_is_row = table.names.is_none();
    let above = text.below_first(table.body.grid.mark);
    let mut calls = vec![
        (None, None),
        (Some(false), None),
        (Some(false), Some(above)),
    ];
    calls.truncate(if first_is_row { 2 } else { 3 });
    // By the mark that the text shows, else by the one that is written.
    let marks = [None, Some(named(mark))];
    let calls = marks.into_iter().flat_map(|delimiter| {
        calls.iter().map(move |&(header, skip_lines)| Call {
            ends: ends.map(|at| Some((at + 1).to_string())),
            header,
            skip_lines,
            delimiter,
            ..Call::default()
        })
    });
    for mut call in calls {
        let options = call.on(table.options);
        let Some(mut then) = tried(text, &options, held)? else {
            continue;
        };
        let rows = then.check(&text.below(&options), &options, held)?;
        let layout = &then.layout;
        let is_right = [layout.source, layout.target] == ends
            && !(first_is_row && layout.header.is_some())
            && !(!first_is_row && call.skip_lines.is_none() && layout.header.is_none())
            && is_table(rows);
        if is_right {
            let says = text.head.direction.map(|says| says.directed);
            let is_directed = says.or(is_directed.then_some(true));
            call.directed = is_directed.filter(|&is| is != layout.is_directed());
            return Ok(Some(call));
        }
    }
    Ok(None)
}
