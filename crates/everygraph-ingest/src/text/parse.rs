// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Lines to rows: field splitting, typed fields, and the columns of a [`Batch`].

use std::ops::Range;

use everygraph_core::widen;

use super::{
    Batch, Delimiter, IdType, Layout, LeadingZeros, Problem, ProblemKind, TextOptions, TimeUnit,
    find, time,
};

/// Bytes of a line kept as the excerpt of a problem.
pub(super) const EXCERPT: usize = 160;

/// Ids of a column of a [`Batch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ids {
    /// Integer ids ([`IdType::Integer`] and [`IdType::Hex`]).
    Integer(Vec<u64>),
    /// Signed integer ids ([`IdType::Signed`]).
    Signed(Vec<i64>),
    /// The bytes of each id ([`IdType::String`]).
    String(Strings),
}

impl Ids {
    /// Number of ids.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Integer(ids) => ids.len(),
            Self::Signed(ids) => ids.len(),
            Self::String(ids) => ids.len(),
        }
    }

    /// Whether there are no ids.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn truncate(&mut self, len: usize) {
        match self {
            Self::Integer(ids) => ids.truncate(len),
            Self::Signed(ids) => ids.truncate(len),
            Self::String(ids) => ids.truncate(len),
        }
    }
}

/// A column of byte strings, stored end to end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Strings {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Strings {
    fn with_capacity(strings: usize, bytes: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(bytes),
            ends: Vec::with_capacity(strings),
        }
    }

    /// Bytes held, with the room reserved.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn held_bytes(&self) -> usize {
        self.bytes.capacity() + self.ends.capacity() * size_of::<usize>()
    }

    /// Makes room for `strings` more strings of `bytes` bytes in all; `grow` is told
    /// the bytes of the room added, and may refuse it, before it is taken.
    pub(crate) fn room<E>(
        &mut self,
        strings: usize,
        bytes: usize,
        grow: impl FnOnce(usize) -> Result<(), E>,
    ) -> Result<(), E> {
        let ends = (self.ends.len() + strings).saturating_sub(self.ends.capacity());
        let more = (self.bytes.len() + bytes).saturating_sub(self.bytes.capacity());
        grow(ends * size_of::<usize>() + more)?;
        self.ends.reserve_exact(strings);
        self.bytes.reserve_exact(bytes);
        Ok(())
    }

    /// Appends `value`.
    pub(crate) fn push_bytes(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
        self.ends.push(self.bytes.len());
    }

    /// Whether `bytes` more bytes fit without the buffer growing.
    fn has_room(&self, bytes: usize) -> bool {
        self.bytes.capacity() - self.bytes.len() >= bytes
    }

    /// Number of strings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether there are no strings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// String `i`.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&[u8]> {
        let end = *self.ends.get(i)?;
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        Some(&self.bytes[start..end])
    }

    /// The strings in order.
    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.len()).filter_map(|i| self.get(i))
    }

    /// Appends the value of `field` of `line`, turning `""` into `"` in a quoted field.
    fn push(&mut self, line: &[u8], field: Field) {
        let value = &line[field.start..field.end];
        if field.escaped {
            let mut quote = false;
            for &b in value {
                if b == b'"' && quote {
                    quote = false;
                    continue;
                }
                quote = b == b'"';
                self.bytes.push(b);
            }
        } else {
            self.bytes.extend_from_slice(value);
        }
        self.ends.push(self.bytes.len());
    }

    fn truncate(&mut self, len: usize) {
        if len < self.ends.len() {
            self.ends.truncate(len);
            self.bytes.truncate(self.ends.last().copied().unwrap_or(0));
        }
    }
}

/// Position of a field in its line; for a quoted field, of the text between the quotes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Field {
    start: usize,
    end: usize,
    /// Quoted, with `""` inside.
    escaped: bool,
}

impl Field {
    pub(super) fn value(self, line: &[u8]) -> &[u8] {
        &line[self.start..self.end]
    }
}

const fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// Whether a line holds no row: blank, or a comment.
pub(super) fn is_skippable(line: &[u8], comments: &[u8]) -> bool {
    line.iter()
        .find(|&&b| !is_blank(b))
        .is_none_or(|b| comments.contains(b))
}

/// Splits `line` into its fields (whitespace when `delimiter` is `None`) and gives each
/// to `visit`, in order.
pub(super) fn each_field(
    line: &[u8],
    delimiter: Option<u8>,
    mut visit: impl FnMut(Field),
) -> Result<(), (ProblemKind, Range<usize>)> {
    let n = line.len();
    let Some(d) = delimiter else {
        let mut i = 0;
        loop {
            while i < n && is_blank(line[i]) {
                i += 1;
            }
            if i == n {
                return Ok(());
            }
            let start = i;
            while i < n && !is_blank(line[i]) {
                i += 1;
            }
            visit(Field {
                start,
                end: i,
                escaped: false,
            });
        }
    };
    let blank = |b: u8| is_blank(b) && b != d;
    let mut i = 0;
    loop {
        let mut s = i;
        while s < n && blank(line[s]) {
            s += 1;
        }
        if d != b'\t' && line.get(s) == Some(&b'"') {
            let mut j = s + 1;
            let mut escaped = false;
            let close = loop {
                match find(b'"', &line[j..]) {
                    None => return Err((ProblemKind::UnclosedQuote, s..n)),
                    Some(k) if line.get(j + k + 1) == Some(&b'"') => {
                        escaped = true;
                        j += k + 2;
                    }
                    Some(k) => break j + k,
                }
            };
            visit(Field {
                start: s + 1,
                end: close,
                escaped,
            });
            let mut k = close + 1;
            while k < n && blank(line[k]) {
                k += 1;
            }
            if k == n {
                return Ok(());
            }
            if line[k] != d {
                return Err((ProblemKind::TextAfterQuote, s..k + 1));
            }
            i = k + 1;
        } else {
            let e = find(d, &line[i..]).map_or(n, |k| i + k);
            let mut t = e;
            while t > s && blank(line[t - 1]) {
                t -= 1;
            }
            visit(Field {
                start: s,
                end: t,
                escaped: false,
            });
            if e == n {
                return Ok(());
            }
            i = e + 1;
        }
    }
}

/// A decimal integer below 2^64.
pub(super) fn decimal(b: &[u8]) -> Result<u64, ProblemKind> {
    if b.is_empty() {
        return Err(ProblemKind::Empty);
    }
    let mut value = 0_u64;
    // Nineteen digits are below 10^19 < 2^64: no check needed.
    if b.len() <= 19 {
        for &c in b {
            let d = c.wrapping_sub(b'0');
            if d > 9 {
                return Err(ProblemKind::NotAnInteger);
            }
            value = value * 10 + u64::from(d);
        }
        return Ok(value);
    }
    let mut overflow = false;
    for &c in b {
        let d = c.wrapping_sub(b'0');
        if d > 9 {
            return Err(ProblemKind::NotAnInteger);
        }
        match value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(d)))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
    }
    if overflow {
        Err(ProblemKind::TooLarge)
    } else {
        Ok(value)
    }
}

/// Whether an identifier has digits and nothing else.
pub(super) fn is_digits(b: &[u8]) -> bool {
    b.iter().all(u8::is_ascii_digit)
}

/// An identifier read as a decimal integer below 2^64: one that starts with a zero, but
/// `0`, is refused, since it is another identifier than the integer without the zero.
pub(super) fn unsigned(b: &[u8]) -> Result<u64, ProblemKind> {
    match b {
        [b'0', rest @ ..] if !rest.is_empty() => Err(if rest.iter().all(u8::is_ascii_digit) {
            ProblemKind::LeadingZero
        } else {
            ProblemKind::NotAnInteger
        }),
        _ => decimal(b),
    }
}

/// An identifier read as a decimal integer that fits in an `i64`, a negative one with a
/// leading `-`. Its digits do not start with a zero, as those of [`unsigned`]; `-0` is 0.
pub(super) fn signed(b: &[u8]) -> Result<i64, ProblemKind> {
    let (negative, digits) = match b.strip_prefix(b"-") {
        Some(digits) if !digits.is_empty() => (true, digits),
        _ => (false, b),
    };
    let magnitude = unsigned(digits).map_err(|e| match e {
        ProblemKind::TooLarge => ProblemKind::OutsideI64,
        e => e,
    })?;
    let value = if negative {
        0_i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    };
    value.ok_or(ProblemKind::OutsideI64)
}

fn hex(b: &[u8]) -> Result<u64, ProblemKind> {
    if b.is_empty() {
        return Err(ProblemKind::Empty);
    }
    let digits = b
        .strip_prefix(b"0x")
        .or_else(|| b.strip_prefix(b"0X"))
        .unwrap_or(b);
    if digits.is_empty() {
        return Err(ProblemKind::NotHex);
    }
    let mut value = 0_u64;
    let mut overflow = false;
    for &c in digits {
        let d = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => return Err(ProblemKind::NotHex),
        };
        match value.checked_mul(16) {
            Some(v) => value = v | u64::from(d),
            None => overflow = true,
        }
    }
    if overflow {
        Err(ProblemKind::TooLarge)
    } else {
        Ok(value)
    }
}

fn float(b: &[u8]) -> Result<f64, ProblemKind> {
    if b.is_empty() {
        return Err(ProblemKind::Empty);
    }
    std::str::from_utf8(b)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(ProblemKind::NotANumber)
}

#[derive(Clone, Copy, Debug)]
enum Expected {
    /// As many fields as the header.
    Exactly(usize),
    /// At least as many as the highest column used needs.
    AtLeast(usize),
}

/// What one part of the input gave.
#[derive(Debug)]
pub(super) struct Partial {
    pub(super) batch: Batch,
    /// Rows the batch holds without growing.
    room: usize,
    pub(super) lines: u64,
    pub(super) invalid: u64,
    pub(super) leading_zeros: LeadingZeros,
    /// Line numbers from 0, relative to the part.
    pub(super) problems: Vec<Problem>,
}

impl Partial {
    pub(super) fn new(batch: Batch, room: usize) -> Self {
        Self {
            batch,
            room,
            lines: 0,
            invalid: 0,
            leading_zeros: LeadingZeros::default(),
            problems: Vec::new(),
        }
    }

    /// Whether the row of a line of `len` bytes fits the batch without a buffer growing:
    /// a field of the line is at most as long as the line.
    fn fits(&self, len: usize) -> bool {
        let b = &self.batch;
        let strings = [&b.source, &b.target]
            .into_iter()
            .filter_map(|ids| match ids {
                Ids::String(s) => Some(s),
                Ids::Integer(_) | Ids::Signed(_) => None,
            })
            .chain(&b.kind)
            .chain(&b.extra);
        b.len() < self.room && strings.into_iter().all(|s| s.has_room(len))
    }

    fn reject(
        &mut self,
        line: u64,
        kind: ProblemKind,
        column: Option<String>,
        span: Option<Range<usize>>,
        text: &[u8],
    ) {
        self.invalid += 1;
        self.problems.push(Problem {
            line,
            kind,
            column,
            span,
            excerpt: text[..text.len().min(EXCERPT)].to_vec(),
        });
    }
}

/// A [`Layout`] compiled for the parsing loop.
#[derive(Debug)]
pub(super) struct CompiledLayout {
    delimiter: Option<u8>,
    comments: Vec<u8>,
    expected: Expected,
    ids: IdType,
    /// [`Layout::digits`].
    digits: Option<usize>,
    time_unit: TimeUnit,
    source: usize,
    target: usize,
    weight: Option<usize>,
    time: Option<usize>,
    kind: Option<usize>,
    extra: Vec<usize>,
    /// The columns `0..=` the highest used: the fields of a line kept.
    columns: usize,
    /// Message names of the columns used, by position.
    names: Vec<(usize, String)>,
    max_line: usize,
    /// Keep at most this many problems per part (all are counted).
    max_problems: usize,
}

/// A rejected field: what, in which column, where.
type Reject = (ProblemKind, Option<usize>, Option<Range<usize>>);

impl CompiledLayout {
    pub(super) fn new(layout: &Layout, options: &TextOptions, max_line: usize) -> Self {
        let used = [layout.source, layout.target]
            .into_iter()
            .chain(layout.weight)
            .chain(layout.time)
            .chain(layout.kind)
            .chain(layout.extra.iter().copied());
        let highest = used.clone().max().unwrap_or(0);
        let expected = match &layout.header {
            Some(names) => Expected::Exactly(names.len()),
            None => Expected::AtLeast(highest + 1),
        };
        Self {
            delimiter: match layout.delimiter {
                Delimiter::Byte(d) => Some(d),
                Delimiter::Auto | Delimiter::Whitespace => None,
            },
            comments: options.comments.clone(),
            expected,
            ids: layout.ids,
            digits: layout.digits,
            time_unit: options.time_unit,
            source: layout.source,
            target: layout.target,
            weight: layout.weight,
            time: layout.time,
            kind: layout.kind,
            extra: layout.extra.clone(),
            columns: highest + 1,
            names: used.map(|i| (i, layout.column_name(i))).collect(),
            max_line,
            max_problems: options.max_problems,
        }
    }

    /// A batch with room for `rows` rows and, in each column of strings, `bytes` bytes.
    pub(super) fn empty_batch(&self, rows: usize, bytes: usize) -> Batch {
        let ids = || match self.ids {
            IdType::String => Ids::String(Strings::with_capacity(rows, bytes)),
            IdType::Signed => Ids::Signed(Vec::with_capacity(rows)),
            _ => Ids::Integer(Vec::with_capacity(rows)),
        };
        let strings = || Strings::with_capacity(rows, bytes);
        Batch {
            source: ids(),
            target: ids(),
            weight: self.weight.map(|_| Vec::with_capacity(rows)),
            time: self.time.map(|_| Vec::with_capacity(rows)),
            kind: self.kind.map(|_| strings()),
            extra: self.extra.iter().map(|_| strings()).collect(),
        }
    }

    /// The most bytes the problems of a part of `lines` lines hold: each with its
    /// excerpt and its column's name, in the slots of a list that grows by
    /// `grow_within` (twice the problems, at least 4, never more than the most kept),
    /// each slot room for a problem and its block (`Tallies`).
    pub(super) fn problems_bytes(&self, lines: u64) -> u64 {
        let name = self.names.iter().map(|(_, n)| n.len()).max().unwrap_or(0);
        let most = widen(self.max_problems);
        let problems = most.min(lines);
        let slots = most.min(problems.saturating_mul(2).max(4));
        let slot = widen(size_of::<(usize, Problem)>());
        problems
            .saturating_mul(widen(EXCERPT + name))
            .saturating_add(slots.saturating_mul(slot))
    }

    /// The bytes [`empty_batch`](Self::empty_batch) allocates for `rows` and `bytes`.
    pub(super) fn batch_bytes(&self, rows: usize, bytes: usize) -> u64 {
        let strings = self.string_columns();
        let ids = if self.ids == IdType::String { 0 } else { 2 };
        let numbers = ids + self.weight.iter().count() + self.time.iter().count();
        let string = rows * size_of::<usize>() + bytes;
        widen(strings * string + numbers * rows * 8)
    }

    /// The columns of a batch that hold strings.
    pub(super) fn string_columns(&self) -> usize {
        let ids = if self.ids == IdType::String { 2 } else { 0 };
        ids + self.kind.iter().count() + self.extra.len()
    }

    /// Parses `text`, whole lines the last of which may lack its line end, then counts
    /// `overlong` as one more line, too long to have been read whole; gives each part to
    /// `each`, in order, a batch of at most `most` rows each.
    pub(super) fn parse(
        &self,
        text: &[u8],
        overlong: Option<&[u8]>,
        most: usize,
        mut each: impl FnMut(Partial),
    ) {
        // A row per line that holds a byte at most, and no column of strings longer than
        // the text: no buffer grows. Blank lines hold no row, so text of line ends alone
        // (a few bytes of a compressed input) reserves none.
        let lines = text
            .split(|&b| b == b'\n')
            .filter(|line| !matches!(line, [] | [b'\r']))
            .count();
        let room = lines.clamp(1, most.max(1));
        let mut at = 0;
        loop {
            let rest = &text[at..];
            let mut part = Partial::new(self.empty_batch(room, rest.len()), room);
            at += self.parse_lines(rest, &mut part);
            if at == text.len() {
                if let Some(text) = overlong {
                    self.overlong(&mut part, text);
                }
                each(part);
                return;
            }
            each(part);
        }
    }

    /// Parses the whole lines of `text` into `part`, the last of which may lack its line
    /// end, until the row of the next line might not fit the batch's room
    /// ([`Partial::fits`]). Returns the bytes of `text` parsed.
    pub(super) fn parse_lines(&self, text: &[u8], part: &mut Partial) -> usize {
        let mut fields = Vec::with_capacity(self.columns);
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let (raw, next) = match find(b'\n', rest) {
                Some(k) => (&rest[..k], at + k + 1),
                None => (rest, text.len()),
            };
            let line_no = part.lines;
            if raw.len() > self.max_line {
                self.reject(
                    part,
                    line_no,
                    (
                        ProblemKind::LineTooLong {
                            limit: self.max_line,
                        },
                        None,
                        None,
                    ),
                    &raw[..self.max_line],
                );
            } else {
                let line = raw.strip_suffix(b"\r").unwrap_or(raw);
                if !is_skippable(line, &self.comments) {
                    if !part.fits(line.len()) {
                        return at;
                    }
                    let rows = part.batch.len();
                    if let Err(reject) = self.row(line, &mut fields, &mut part.batch) {
                        if reject.0 == ProblemKind::LeadingZero {
                            part.leading_zeros.rows += 1;
                            part.leading_zeros.identifiers += self.leading_zeros(line, &fields);
                        }
                        truncate(&mut part.batch, rows);
                        self.reject(part, line_no, reject, line);
                    }
                }
            }
            part.lines += 1;
            at = next;
        }
        at
    }

    /// Counts `text` as one more line of `part`, too long to have been read whole.
    pub(super) fn overlong(&self, part: &mut Partial, text: &[u8]) {
        let line_no = part.lines;
        part.lines += 1;
        self.reject(
            part,
            line_no,
            (
                ProblemKind::LineTooLong {
                    limit: self.max_line,
                },
                None,
                None,
            ),
            &text[..text.len().min(self.max_line)],
        );
    }

    fn reject(&self, part: &mut Partial, line: u64, (kind, column, span): Reject, text: &[u8]) {
        if part.problems.len() < self.max_problems {
            super::grow_within(&mut part.problems, 1, self.max_problems);
            let named = |i| self.names.iter().find(|&&(c, _)| c == i);
            let column = column.and_then(named).map(|(_, n)| n.clone());
            part.reject(line, kind, column, span, text);
        } else {
            part.invalid += 1;
        }
    }

    /// Appends the row of `line` to `batch`; on error, may leave part of it there.
    fn row(&self, line: &[u8], fields: &mut Vec<Field>, batch: &mut Batch) -> Result<(), Reject> {
        // The fields up to the highest column used, so that a line of many fields
        // holds no more: `fields` never grows past its first room.
        fields.clear();
        let mut found = 0;
        each_field(line, self.delimiter, |field| {
            if found < self.columns {
                fields.push(field);
            }
            found += 1;
        })
        .map_err(|(kind, span)| (kind, None, Some(span)))?;
        match self.expected {
            Expected::Exactly(header) if found != header => {
                return Err((ProblemKind::FieldsNotHeader { found, header }, None, None));
            }
            Expected::AtLeast(needed) if found < needed => {
                return Err((ProblemKind::TooFewFields { found, needed }, None, None));
            }
            _ => {}
        }
        let at = |column: usize, kind: ProblemKind| {
            let field = fields[column];
            (kind, Some(column), Some(field.start..field.end))
        };
        if let Some(digits) = self.digits {
            for c in [self.source, self.target] {
                let id = fields[c].value(line);
                if !id.is_empty() && is_digits(id) != (c == digits) {
                    return Err(at(c, ProblemKind::OtherKind));
                }
            }
        }
        self.id(line, fields[self.source], &mut batch.source)
            .map_err(|k| at(self.source, k))?;
        self.id(line, fields[self.target], &mut batch.target)
            .map_err(|k| at(self.target, k))?;
        if let (Some(c), Some(out)) = (self.weight, batch.weight.as_mut()) {
            out.push(float(fields[c].value(line)).map_err(|k| at(c, k))?);
        }
        if let (Some(c), Some(out)) = (self.time, batch.time.as_mut()) {
            out.push(time::parse(fields[c].value(line), self.time_unit).map_err(|k| at(c, k))?);
        }
        if let (Some(c), Some(out)) = (self.kind, batch.kind.as_mut()) {
            out.push(line, fields[c]);
        }
        for (&c, out) in self.extra.iter().zip(&mut batch.extra) {
            out.push(line, fields[c]);
        }
        Ok(())
    }

    /// The identifiers of `line` that start with a zero.
    fn leading_zeros(&self, line: &[u8], fields: &[Field]) -> u64 {
        let zero = |c: usize| signed(fields[c].value(line)) == Err(ProblemKind::LeadingZero);
        let other = self.target != self.source && zero(self.target);
        u64::from(zero(self.source)) + u64::from(other)
    }

    fn id(&self, line: &[u8], field: Field, out: &mut Ids) -> Result<(), ProblemKind> {
        match out {
            Ids::Integer(ids) => ids.push(match self.ids {
                IdType::Hex => hex(field.value(line))?,
                _ => unsigned(field.value(line)).map_err(|e| match signed(field.value(line)) {
                    Ok(_) => ProblemKind::Negative,
                    Err(ProblemKind::LeadingZero) => ProblemKind::LeadingZero,
                    Err(_) => e,
                })?,
            }),
            Ids::Signed(ids) => ids.push(signed(field.value(line))?),
            Ids::String(ids) => {
                if field.start == field.end {
                    return Err(ProblemKind::Empty);
                }
                ids.push(line, field);
            }
        }
        Ok(())
    }
}

/// Bytes `batch` holds, with the room reserved.
#[cfg(feature = "test-hooks")]
pub(super) fn heap_bytes(batch: &Batch) -> u64 {
    let ids = |ids: &Ids| match ids {
        Ids::Integer(v) => v.capacity() * 8,
        Ids::Signed(v) => v.capacity() * 8,
        Ids::String(s) => s.held_bytes(),
    };
    let numbers = batch.weight.as_ref().map_or(0, Vec::capacity)
        + batch.time.as_ref().map_or(0, Vec::capacity);
    let strings: usize = batch
        .kind
        .iter()
        .chain(&batch.extra)
        .map(Strings::held_bytes)
        .sum();
    widen(ids(&batch.source) + ids(&batch.target) + numbers * 8 + strings)
}

/// Cuts every column of `batch` back to `rows` rows.
pub(crate) fn truncate(batch: &mut Batch, rows: usize) {
    batch.source.truncate(rows);
    batch.target.truncate(rows);
    if let Some(column) = batch.weight.as_mut() {
        column.truncate(rows);
    }
    if let Some(column) = batch.time.as_mut() {
        column.truncate(rows);
    }
    if let Some(column) = batch.kind.as_mut() {
        column.truncate(rows);
    }
    for column in &mut batch.extra {
        column.truncate(rows);
    }
}
