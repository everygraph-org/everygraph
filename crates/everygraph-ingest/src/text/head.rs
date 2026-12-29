// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The head of a text: the lines before its header or its first row.

use super::format::{is_konect, konect};
use super::parse::{EXCERPT, each_field, is_blank, is_empty};
use super::{Comments, Compression, Delimiter, Direction, TextOptions, find};

/// The delimiters that a text is looked at for, in order; blanks are the last.
pub(super) const DELIMITERS: [Option<u8>; 5] =
    [Some(b'\t'), Some(b','), Some(b';'), Some(b'|'), None];

/// What the lines passed over at the head of a text say. Every line after them is a row.
#[derive(Debug)]
pub(super) struct Head {
    /// The compression of the text that they were read from.
    pub(super) compression: Compression,
    /// The lines to pass over, whatever they are.
    skip: u64,
    /// Whether lines that start with `#` or `%` are comments.
    comments: bool,
    /// The separator: the one asked for, else the one that the first line says, of Excel or of
    /// KONECT.
    pub(super) delimiter: Delimiter,
    /// Whether the start of the text is inside a comment, longer than all that is looked at.
    within: bool,
    /// Whether a comment has no end but has a `\r` in it: the lines of the text end so.
    pub(super) carriage_returns: bool,
    /// Lines passed over, comments and empty ones.
    pub(super) lines: u64,
    /// Those that are comments.
    passed: u64,
    first: Option<String>,
    pub(super) direction: Option<Direction>,
    /// The numbers of fields, as bits, of the comments that have no blank after their first
    /// byte: with the separator, where that is known, else with each of [`DELIMITERS`].
    fields: [u64; DELIMITERS.len()],
}

impl Head {
    pub(super) fn new(options: &TextOptions, compression: Compression) -> Self {
        Self {
            compression,
            skip: options.skip_lines,
            comments: options.comments,
            delimiter: options.delimiter,
            within: false,
            carriage_returns: false,
            lines: 0,
            passed: 0,
            first: None,
            direction: None,
            fields: [0; DELIMITERS.len()],
        }
    }

    /// Passes over the lines to skip, then the comments and the empty lines, at the start of
    /// `text`, whose last line may go on unless `complete`. Returns the bytes of the lines passed over. When `text`
    /// is the `most` that is looked at, it passes over the part of a comment that fills it.
    pub(super) fn pass(&mut self, text: &[u8], complete: bool, most: bool) -> usize {
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let end = find(b'\n', rest);
            let start = rest.iter().find(|&&b| !is_blank(b));
            let skipped = self.lines < self.skip;
            let comment = skipped || self.comments && matches!(start, Some(b'#' | b'%'));
            let next = match end {
                Some(k) => k + 1,
                None if complete || self.within || most && at == 0 && comment => rest.len(),
                None => return at,
            };
            let line = rest[..next].trim_ascii_end();
            if !self.within && !skipped && !is_empty(line, None) {
                if comment {
                    self.comment(line);
                } else if let Some(separator) = of_excel(line).filter(|_| self.lines == 0) {
                    if self.delimiter == Delimiter::Auto {
                        self.delimiter = Delimiter::Byte(separator);
                    }
                } else {
                    return at;
                }
            }
            if comment || self.within {
                self.carriage_returns = end.is_none() && line.contains(&b'\r');
            }
            self.within = end.is_none() && !complete;
            self.lines += u64::from(!self.within);
            at += next;
        }
        at
    }

    fn comment(&mut self, line: &[u8]) {
        if self.first.is_none() {
            let start = &line[..line.len().min(EXCERPT)];
            self.first = Some(String::from_utf8_lossy(start).into_owned());
        }
        // KONECT writes blanks and tabs in one row: both separate its fields.
        if self.lines == 0 && self.delimiter == Delimiter::Auto && is_konect(line) {
            self.delimiter = Delimiter::Whitespace;
        }
        // It says the direction on the first line of a file too.
        self.direction = (self.direction)
            .or_else(|| (self.lines == 0).then(|| of_konect(line)).flatten())
            .or_else(|| of_snap(line));
        self.passed += 1;
        if line
            .trim_ascii_start()
            .get(1)
            .is_none_or(u8::is_ascii_whitespace)
        {
            return;
        }
        for (fields, delimiter) in self.fields.iter_mut().zip(DELIMITERS) {
            let delimiter = match self.delimiter {
                Delimiter::Auto => delimiter,
                Delimiter::Whitespace => None,
                Delimiter::Byte(d) => Some(d),
            };
            if let Some(count) = count(line, delimiter) {
                *fields |= 1 << count.min(63);
            }
        }
    }

    /// The comments of a text whose rows have `columns` fields that `delimiter` separates;
    /// one without a row when `columns` is `None`.
    pub(super) fn comments(self, delimiter: Option<u8>, columns: Option<usize>) -> Comments {
        let of = |fields: u64| match columns {
            Some(columns) => fields & 1 << columns.min(63) != 0,
            // Two fields or more.
            None => fields > 0b11,
        };
        let asked = self.delimiter != Delimiter::Auto;
        let same = |d: Option<u8>| columns.is_none() || asked || d == delimiter;
        let may_be_rows = (self.fields.into_iter().zip(DELIMITERS)).any(|(f, d)| same(d) && of(f));
        Comments {
            lines: self.passed,
            first: self.first,
            may_be_rows,
        }
    }
}

/// The separator that a first line `sep=;` tells Excel, which other programs write for it.
fn of_excel(line: &[u8]) -> Option<u8> {
    let line = line
        .strip_prefix(b"\"")
        .map_or(line, |line| line.trim_suffix(b"\""));
    match line.split_at_checked(4)? {
        (word, &[separator]) if word.eq_ignore_ascii_case(b"sep=") => Some(separator),
        _ => None,
    }
}

/// The number of fields of `line`; `None` for a malformed one.
pub(super) fn count(line: &[u8], delimiter: Option<u8>) -> Option<usize> {
    let mut count = 0;
    let whole = each_field(line, delimiter, |_| count += 1);
    whole.is_ok().then_some(count)
}

/// The direction that the first line of a KONECT file says (`% asym`, `% sym`).
fn of_konect(line: &[u8]) -> Option<Direction> {
    let word = konect(line)?;
    [("% asym", true), ("% sym", false)]
        .into_iter()
        .find(|(comment, _)| word.eq_ignore_ascii_case(&comment.as_bytes()[2..]))
        .map(|(comment, directed)| Direction { directed, comment })
}

/// The direction that a comment of a SNAP file says: `# Directed graph` or
/// `# Undirected graph` and what follows.
fn of_snap(line: &[u8]) -> Option<Direction> {
    let line = line.trim_ascii_start()[1..].trim_ascii_start();
    [("# Directed graph", true), ("# Undirected graph", false)]
        .into_iter()
        .find(|(comment, _)| {
            let words = &comment.as_bytes()[2..];
            let (start, rest) = line.split_at(line.len().min(words.len()));
            start.eq_ignore_ascii_case(words)
                && !rest.first().is_some_and(u8::is_ascii_alphanumeric)
        })
        .map(|(comment, directed)| Direction { directed, comment })
}
