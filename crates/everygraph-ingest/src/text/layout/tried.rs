// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A call tried on the bytes that are there, as an opening with it would settle them.

use super::mark::named;
use super::reading::{Call, Claim, Reading};
use super::settled::Settled;
use super::value::is_word;
use super::{Held, Tell, Text, Verdict, may_be_table, settle};
use crate::text::head::Head;
use crate::text::parse::lines_of;
use crate::text::{Delimiter, FirstLine, IdType, OnInvalid, TextError, TextOptions, widen};

/// What an opening must settle for a call to be right.
#[derive(Clone, Copy, Debug)]
pub(super) struct Expected {
    pub(super) ends: [usize; 2],
    /// The weight, the time and the types.
    pub(super) others: (Option<usize>, Option<usize>, Option<[usize; 2]>),
    pub(super) mark: Option<u8>,
    pub(super) has_header: bool,
    /// The lines that are passed over for this table, where some are.
    pub(super) above: u64,
}

impl Expected {
    fn is(&self, then: &Settled) -> bool {
        let layout = &then.layout;
        let is_below = self.above == 0 || then.lines_before == self.above;
        !then.has_other
            && is_below
            && [layout.source, layout.target] == self.ends
            && (layout.weight, layout.time, layout.types) == self.others
            && layout.delimiter == named(self.mark)
            && layout.header.is_some() == self.has_header
    }
}

/// A call that a refusal or a note may offer, and what it gives.
#[derive(Debug)]
pub(super) struct Offer {
    pub(super) call: Call,
    pub(super) then: Settled,
    /// The first rows that have the form of the table, and those that have not ([`Settled::check`]).
    pub(super) rows: [u64; 2],
    /// [`Reading::leaves_out`].
    pub(super) leaves_out: Option<[u64; 2]>,
    /// Whether the first line that the call passes over has the form of a row, and whether one after
    /// it has.
    pub(super) passes_rows: [bool; 2],
}

/// What `call` gives beside the options `given`, `then` being what an opening with it settles: the one
/// place that says whether a call is offered. It is one only where it changes what was asked, and by
/// the lines that are there
///
/// - an edge is read. Where the ends have only words for none, these are nodes: the call asks for
///   text;
/// - no row is refused: the call leaves out those that are not valid, and says how many;
/// - the lines that it passes over have no row, but the first, which may be a title of that form, or
///   above a line that surely has the names.
pub(super) fn offer(
    text: &Text<'_>,
    given: &TextOptions,
    mut call: Call,
    mut then: Settled,
    held: &mut Held<'_>,
) -> Result<Option<Offer>, TextError> {
    let mut options = call.on(given);
    let mut rows = then.check(&text.below(&options), &options, held)?;
    if then.has_no_value() && options.ids != IdType::String {
        call.ids = Some(IdType::String);
        let has_header = then.layout.header.is_some();
        let mut as_text = tried(text, &call.on(given), held)?;
        if (as_text.as_ref()).is_some_and(|then| then.layout.header.is_some() != has_header) {
            call.header = Some(has_header);
            as_text = tried(text, &call.on(given), held)?;
        }
        let Some(as_text) = as_text else {
            return Ok(None);
        };
        then = as_text;
        options = call.on(given);
        rows = then.check(&text.below(&options), &options, held)?;
    }
    let [valid, invalid] = then.first_rows;
    if invalid > 0 {
        call.skip_invalid = given.on_invalid == OnInvalid::Refuse;
        options = call.on(given);
    }
    if valid == 0 || options == *given {
        return Ok(None);
    }
    // An opening refuses what may be no table, and where it leaves out rows a title.
    let is_guess = then.layout.first_line == FirstLine::Guessed;
    let may_be_title = rows[1] > 2 && !is_table(rows) && (is_guess || then.may_be_title(rows));
    if may_be_title || !may_be_table(then.with_words()) {
        return Ok(None);
    }
    let below = text.below(&options);
    let passed = &text.sample[..text.sample.len() - below.sample.len()];
    let first = super::records(passed, true, None, 1, text.tuning);
    let (above, others) = passed.split_at(first.first().map_or(0, |first| first.end));
    let passes_rows = [
        then.has_a_row(above, &below, &options, held)?,
        then.has_a_row(others, &below, &options, held)?,
    ];
    let layout = &then.layout;
    // By the name of a column that the call has the line of that name is a header.
    let has_name = |end: &String| end.parse::<usize>().is_err();
    let is_sure = layout.header.is_some()
        && layout.first_line == FirstLine::Sure
        && !call.ends.iter().flatten().any(has_name);
    if passes_rows[1] && !is_sure {
        return Ok(None);
    }
    Ok(Some(Offer {
        call,
        rows,
        leaves_out: (invalid > 0).then_some([valid, invalid]),
        passes_rows,
        then,
    }))
}

impl Offer {
    /// The table that it gives, which is the right one where the text is what `counts_on` says.
    pub(super) fn reading(&self, counts_on: Vec<Claim>) -> Reading {
        let layout = &self.then.layout;
        Reading {
            call: self.call.clone(),
            ends: [layout.source, layout.target],
            counts_on,
            leaves_out: self.leaves_out,
            asks_form: self.then.fault.is_some(),
        }
    }
}

/// What `call` gives, tried on the lines that are there.
pub(super) fn offered(
    text: &Text<'_>,
    given: &TextOptions,
    call: Call,
    held: &mut Held<'_>,
) -> Result<Option<Offer>, TextError> {
    match tried(text, &call.on(given), held)? {
        Some(then) => offer(text, given, call, then, held),
        None => Ok(None),
    }
}

/// `call` with what it must say so that `text` is what is `wanted`: nothing more where that is
/// enough, else whether there is a header, else the mark, else that a `#` starts a row.
pub(super) fn pinned(
    text: &Text<'_>,
    given: &TextOptions,
    mut call: Call,
    wanted: Expected,
    held: &mut Held<'_>,
) -> Result<Option<Offer>, TextError> {
    let steps: [fn(&mut Call, &Expected); 4] = [
        |_, _| {},
        |call, wanted| call.header = Some(wanted.has_header),
        |call, wanted| call.delimiter = Some(named(wanted.mark)),
        |call, _| call.comments = Some(false),
    ];
    for step in steps {
        step(&mut call, &wanted);
        if let Some(then) = tried(text, &call.on(given), held)?
            && wanted.is(&then)
        {
            let found = offer(text, given, call, then, held)?;
            return Ok(found.filter(|found| has_rows(found.rows)));
        }
    }
    Ok(None)
}

/// What an opening of `text` with `options` settles; `None` where it is refused. The form of the
/// values is no question of the table.
pub(super) fn tried(
    text: &Text<'_>,
    options: &TextOptions,
    held: &mut Held<'_>,
) -> Result<Option<Settled>, TextError> {
    let before = held.bytes();
    let found = settle(&text.below(options), options, Tell::Nothing, held);
    held.back_to(before)?;
    match found {
        Ok(Verdict::Read(settled)) => Ok(Some(*settled)),
        Err(e @ TextError::Budget(_)) => Err(e),
        _ => Ok(None),
    }
}

impl<'a> Text<'a> {
    /// The text as an opening with `options` starts it, where these pass over more lines.
    pub(super) fn below(&self, options: &TextOptions) -> Self {
        let mut head = Head::new(options, self.head.compression);
        if options.skip_lines <= self.head.lines {
            // The separator of an option comes before that of a comment.
            let mut same = self.clone();
            if options.delimiter != Delimiter::Auto {
                same.head.delimiter = options.delimiter;
            }
            return same;
        }
        head.lines = self.head.lines;
        let passed = head.pass(self.sample, self.complete, true);
        Self {
            sample: &self.sample[passed..],
            head,
            ..self.clone()
        }
    }

    /// Whether the first line has a word: one of figures alone is no title above rows of them.
    pub(super) fn starts_with_words(&self) -> bool {
        let first = super::records(self.sample, self.complete, None, 1, self.tuning);
        let line = first.first().map_or(&b""[..], |first| first.text);
        line.split(u8::is_ascii_whitespace).any(is_word)
    }

    /// The lines of the file up to the end of the first record by `mark`.
    pub(super) fn below_first(&self, mark: Option<u8>) -> u64 {
        let first = super::records(self.sample, self.complete, mark, 1, self.tuning);
        let lines = first
            .first()
            .map_or(0, |first| widen(first.line) + lines_of(first.text));
        self.head.lines + lines
    }
}

/// Whether the first rows, valid and not, are of a table by the columns that are asked for: the rest
/// is for the read to say.
pub(super) fn has_rows([valid, invalid]: [u64; 2]) -> bool {
    valid > 0 && 10 * valid >= valid + invalid
}

/// Whether the first rows are of a table where another is as likely: 9 in 10 are valid at the least,
/// or in a small one all but a rule and a total.
pub(super) fn is_table([valid, invalid]: [u64; 2]) -> bool {
    valid > 0 && (valid >= invalid.saturating_mul(9) || invalid <= valid.min(2))
}

#[cfg(test)]
mod tests {
    use super::is_table;

    #[test]
    fn a_table_has_nine_valid_rows_of_ten_or_all_but_two_of_a_small_one() {
        for rows in [[1, 0], [1, 1], [2, 2], [9, 2], [27, 3], [900, 100]] {
            assert!(is_table(rows), "{rows:?}");
        }
        for rows in [
            [0, 0],
            [0, 1],
            [1, 2],
            [2, 3],
            [26, 3],
            [20, 10],
            [899, 100],
        ] {
            assert!(!is_table(rows), "{rows:?}");
        }
    }
}
