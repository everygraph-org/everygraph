// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where the records of a text end: at the line breaks that are in no quoted cell.
//!
//! A cell is quoted when it starts with `"`, and the first `"` after it that is not doubled is
//! followed by a separator, a line end or the end of the text, all within
//! [`limit`](Records::limit) bytes of the start of the record. Every other `"` is text. So a
//! quote that nobody closed costs its own line and not the rest of the file, and what a line
//! break means depends on a bounded number of the bytes before it.
//!
//! # From the middle of a text
//!
//! A line that starts there is a record, or it is inside a cell. It is not inside one when the
//! next `"` that is not doubled cannot close a cell ([`Records::is_start`]): the opening quote
//! of `"Smith"` cannot. Such a line is found within a few records in any file that a program
//! writes, and from it the records are followed to the place asked for. Where a text has none
//! (each cell with a quote starts with a line break), its records are followed from their start.

use memchr::{memchr, memchr2, memrchr};

use super::find;
use super::parse::is_blank;
use super::tuning::{TUNING, Tuning};

/// The rule that ends the records of a text.
#[derive(Clone, Copy, Debug)]
pub(super) struct Records {
    /// What separates the fields: blanks when it is `None`.
    pub(super) delimiter: Option<u8>,
    /// The most bytes of a record, without its line break.
    pub(super) limit: usize,
    /// Whether a cell may hold a line break. Not in the parts of a text that is not all there.
    pub(super) quoted: bool,
    /// Before a place in the text, how far a sure start is looked for before all the records
    /// are followed.
    pub(super) near: usize,
}

/// What a `"` at the start of a field is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Quote {
    /// The start of a quoted cell.
    Cell {
        /// Where its closing quote is.
        close: usize,
        /// Where the blanks after it end: at the separator, at the next field, or at the end of
        /// the record.
        next: usize,
        /// Whether it holds `""`.
        escaped: bool,
    },
    /// Text: the quote that would close the cell has text after it, which ends here.
    TextAfter(usize),
    /// Text: no quote closes the cell.
    Unclosed,
    /// The text that was given does not say.
    More,
}

/// Where a record ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    /// Here, after its line break if it has one.
    At(usize),
    /// At the first line break after the text that was given: the record is too long.
    Long,
    /// The text that was given does not say.
    More,
}

/// The first record that starts at a place or after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Next {
    /// Here.
    Start(usize),
    /// After the record that starts here, before that place: it is too long.
    AfterLong(usize),
    /// After the record that starts here, before that place: the text that was given does not
    /// say where it ends.
    After(usize),
}

impl Records {
    pub(super) const fn new(delimiter: Option<u8>, tuning: &Tuning) -> Self {
        Self {
            delimiter,
            limit: tuning.max_line,
            quoted: true,
            near: tuning.step,
        }
    }

    /// The rule for a line that is known to be a record.
    pub(super) const fn of_lines(delimiter: Option<u8>) -> Self {
        Self::new(delimiter, &TUNING)
    }

    /// What the `"` before `from` in `text` is, `whole` when the text goes on for no more bytes.
    /// `inside` is whether a line break came before in the same cell.
    ///
    /// Tabs and blanks separate the fields of files that are often written without quotes: there
    /// a cell that holds a line break holds no separator. A title that starts with a `"` which
    /// the title of a later line ends with is so no cell.
    #[inline(always)]
    pub(super) fn quote(self, text: &[u8], from: usize, whole: bool, inside: bool) -> Quote {
        let ended = if whole { Quote::Unclosed } else { Quote::More };
        let (mut at, mut escaped) = (from, false);
        let close = loop {
            // Most cells are short, and end before a search of many bytes at a time starts.
            let (head, rest) = text[at..].split_at(text.len().min(at + 32) - at);
            let quote = find(b'"', head).or_else(|| Some(memchr(b'"', rest)? + head.len()));
            match quote.map(|k| at + k) {
                None => {
                    #[cfg(test)]
                    tests::looked_at(text.len() - from);
                    return ended;
                }
                Some(k) if text.get(k + 1) == Some(&b'"') => {
                    escaped = true;
                    at = k + 2;
                }
                // The next byte may double it.
                Some(k) if k + 1 == text.len() && !whole => return Quote::More,
                Some(k) => break k,
            }
        };
        #[cfg(test)]
        tests::looked_at(close + 1 - from);
        let mut next = close + 1;
        while text.get(next).is_some_and(|&b| self.is_blank(b)) {
            next += 1;
        }
        let ends = match &text[next..] {
            [] | [b'\r'] if !whole => return Quote::More,
            [] | [b'\n', ..] | [b'\r', b'\n', ..] => true,
            [b, ..] => self.delimiter.map_or(next > close + 1, |d| d == *b),
        };
        let cell = &text[from..close];
        if !ends {
            Quote::TextAfter(next + 1)
        } else if !self.is_strict()
            && (inside || memchr(b'\n', cell).is_some())
            && cell.iter().any(|&b| self.separates(b))
        {
            Quote::Unclosed
        } else {
            Quote::Cell {
                close,
                next,
                escaped,
            }
        }
    }

    /// Whether a quote that is out of its place makes the row invalid. Else it is read as it is
    /// written.
    pub(super) const fn is_strict(self) -> bool {
        !matches!(self.delimiter, None | Some(b'\t'))
    }

    /// Whether `b` is a blank that separates nothing.
    fn is_blank(self, b: u8) -> bool {
        is_blank(b) && Some(b) != self.delimiter
    }

    fn separates(self, b: u8) -> bool {
        self.delimiter.map_or(is_blank(b), |d| b == d)
    }

    /// Where the record at the start of `text` ends; `whole` when `text` goes to the end of the
    /// input, which ends the last one.
    pub(super) fn end(self, text: &[u8], whole: bool) -> End {
        let (longest, all) = self.longest(text, whole);
        let mut at = 0;
        while let Some(k) = memchr2(b'\n', b'"', &text[at..]) {
            let found = at + k;
            at = found + 1;
            if text[found] == b'\n' {
                return End::At(at);
            }
            if !self.quoted || found >= self.limit {
                match memchr(b'\n', &text[at..]) {
                    Some(k) => return End::At(at + k + 1),
                    None => break,
                }
            }
            if self.starts_field(text, found) {
                match self.quote(longest, at, all, false) {
                    // The end of the longest record is no end of the text.
                    Quote::Cell { next, .. } if next <= self.limit => at = next,
                    Quote::More => return End::More,
                    _ => {}
                }
            }
        }
        if whole {
            End::At(text.len())
        } else if text.len() > self.limit {
            End::Long
        } else {
            End::More
        }
    }

    /// The bytes of `text` that say what the quotes of the record at its start are, those of the
    /// longest record with its line break, and whether they are all that can say it. `whole` as
    /// for [`end`](Self::end): one `\r` may end a last line that lacks its `\n`.
    fn longest(self, text: &[u8], whole: bool) -> (&[u8], bool) {
        if text.len() > self.limit {
            (&text[..=self.limit], true)
        } else if whole {
            (text.strip_suffix(b"\r").unwrap_or(text), true)
        } else {
            (text, false)
        }
    }

    /// Whether the byte at `at` is the first of a field of the record at the start of `text`,
    /// after its blanks.
    fn starts_field(self, text: &[u8], at: usize) -> bool {
        let before = &text[..at];
        match self.delimiter {
            None => before.last().is_none_or(|&b| is_blank(b)),
            Some(d) => (before.iter().rev())
                .find(|&&b| !self.is_blank(b))
                .is_none_or(|&b| b == d),
        }
    }

    /// Whether the line at `at` is sure to start a record, whatever is before it: the next quote
    /// cannot close a cell. `whole` as for [`end`](Self::end).
    pub(super) fn is_start(self, text: &[u8], at: usize, whole: bool) -> bool {
        !self.quoted || self.until_quote(text, at, whole).is_ok()
    }

    /// Whether the line at `at` is sure to start a record (`Ok`), and in either case how far the
    /// same is true of each line after it: to the quote that says it, or to where the longest
    /// record that starts there ends.
    fn until_quote(self, text: &[u8], at: usize, whole: bool) -> Result<usize, usize> {
        let (longest, all) = self.longest(&text[at..], whole);
        match self.quote(longest, 0, all, true) {
            Quote::Cell { close, .. } => Err(at + close),
            Quote::More => Err(text.len()),
            Quote::TextAfter(end) => Ok(at + end),
            Quote::Unclosed => Ok(at + longest.len()),
        }
    }

    /// The last line of those in `text` up to `upto` that is found sure to start a record. No
    /// byte is looked at more than twice for the lines before it.
    pub(super) fn sure_start(self, text: &[u8], upto: usize, whole: bool) -> Option<usize> {
        let line = |from: usize| memchr(b'\n', text.get(from..upto)?).map(|k| from + k + 1);
        let (mut found, mut at) = (None, line(0));
        while let Some(start) = at {
            let same = self.until_quote(text, start, whole);
            if same.is_ok() {
                found = Some(start);
            }
            let (Ok(upto) | Err(upto)) = same;
            at = line(upto);
        }
        found
    }

    /// The first record at `at` or after it, a record being known to start at `from`, before it.
    /// `whole` as for [`end`](Self::end).
    pub(super) fn next(self, text: &[u8], from: usize, at: usize, whole: bool) -> Next {
        let line = memrchr(b'\n', &text[from..at]).map_or(from, |k| from + k + 1);
        // A cell that is open there was opened within the longest record.
        let within = from.max(line.saturating_sub(self.limit));
        let mut start = if !self.quoted || memrchr(b'"', &text[within..line]).is_none() {
            line
        } else {
            let near = from.max(at.saturating_sub(self.near));
            (self.sure_start(&text[near..], at - near, whole)).map_or(from, |k| near + k)
        };
        while start < at {
            match self.end(&text[start..], whole) {
                End::At(k) => start += k,
                End::Long => return Next::AfterLong(start),
                End::More => return Next::After(start),
            }
        }
        Next::Start(start)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::num::NonZeroUsize;

    use everygraph_core::{Memory, MemorySource, par};

    use super::super::{Delimiter, Header, OnInvalid, TextOptions, TextReader, tuning::Tuning};

    thread_local! {
        static LOOKED_AT: Cell<usize> = const { Cell::new(0) };
    }

    /// Counts the bytes that one search for the end of a cell looked at.
    pub(super) fn looked_at(bytes: usize) {
        LOOKED_AT.set(LOOKED_AT.get() + bytes);
    }

    /// The bytes that a read of `text` on one thread looks at for the ends of cells.
    fn looked_at_in(text: &str) -> usize {
        let tuning = Tuning {
            chunk: 1 << 14,
            step: 1 << 10,
            window: 1 << 16,
            piece: 1 << 14,
            max_line: 1 << 12,
            piece_rows: 1 << 10,
            zstd_group: 1 << 16,
        };
        let options = TextOptions {
            delimiter: Delimiter::Byte(b','),
            header: Header::Absent,
            on_invalid: OnInvalid::Skip,
            ..TextOptions::default()
        };
        let read = || {
            LOOKED_AT.set(0);
            let source = MemorySource::new(text.as_bytes());
            let reader = TextReader::open_tuned(source, &options, tuning, &Memory::unlimited());
            reader.unwrap().read(|batch| batch.len()).unwrap();
            LOOKED_AT.get()
        };
        par::with_threads(NonZeroUsize::MIN, read).unwrap()
    }

    /// The work is linear in the text, whatever its quotes: cells of line breaks as long as a
    /// record may be, and lines whose quotes are all doubled, so that none closes a cell.
    #[test]
    fn each_byte_is_looked_at_a_few_times() {
        let cell = format!("a,\"{}\"\n", "\n".repeat(4000));
        for part in [
            &*cell,
            "x,\"\"a,\"\"b\n",
            "x,\"y\"\"\n",
            "a,b,\"\nc,d,\n\"\n",
        ] {
            let text = |bytes: usize| "a,b,c\n".repeat(100) + &part.repeat(bytes / part.len());
            for bytes in [1 << 18, 1 << 20] {
                let found = looked_at_in(&text(bytes));
                assert!(found <= 16 * bytes, "{found} for {bytes}: {:?}", &part[..8]);
            }
        }
    }
}
