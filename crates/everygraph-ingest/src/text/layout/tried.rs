// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A call tried on the bytes that are there, as an opening with it would settle them.

use super::mark::named;
use super::reading::Call;
use super::settled::Settled;
use super::value::is_word;
use super::{Held, Tell, Text, Verdict, settle};
use crate::text::head::Head;
use crate::text::parse::lines_of;
use crate::text::{Delimiter, IdType, TextError, TextOptions, widen};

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

/// `call` with what it must say so that `text` is what is `wanted`: nothing more where that is
/// enough, else whether there is a header, else the mark, else that a `#` starts a row. Where no row
/// has a value at both ends, their words for none are nodes: it asks for text.
pub(super) fn pinned(
    text: &Text<'_>,
    options: &TextOptions,
    mut call: Call,
    wanted: Expected,
    held: &mut Held<'_>,
) -> Result<Option<(Call, Settled)>, TextError> {
    let steps: [fn(&mut Call, &Expected); 4] = [
        |_, _| {},
        |call, wanted| call.header = Some(wanted.has_header),
        |call, wanted| call.delimiter = Some(named(wanted.mark)),
        |call, _| call.comments = Some(false),
    ];
    for step in steps {
        step(&mut call, &wanted);
        let options = call.on(options);
        let Some(mut then) = tried(text, &options, held)? else {
            continue;
        };
        if wanted.is(&then) {
            let below = text.below(&options);
            let mut rows = then.check(&below, &options, held)?;
            if then.has_no_value {
                call.ids = Some(IdType::String);
                let options = call.on(&options);
                let Some(as_text) = tried(text, &options, held)? else {
                    return Ok(None);
                };
                then = as_text;
                rows = then.check(&below, &options, held)?;
            }
            return Ok(has_rows(rows).then_some((call, then)));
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
