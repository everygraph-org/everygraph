// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of a text, from its first lines after its head.
//!
//! A text may be more than one table: another mark may separate its columns, its first line may be a
//! row or a title, a name may be missing, a column may have no nodes. So the layout is not a chain
//! of guesses. Each part gives all the answers that are left once its signs are read:
//!
//! 1. [`grid`] cuts the first records into cells by a mark, and [`mark`] takes the one that the
//!    signs of the text leave;
//! 2. [`first`] says what the first line is;
//! 3. [`table`] lays its names over the columns, and [`ends`] gives a table for each answer to the
//!    columns that may have nodes or none; [`arrow`] adds the two beside an arrow;
//! 4. where one table is left, [`settled`] reads its identifiers, its numbers and its times;
//! 5. where more are left, [`ways`] gives each its call, which is [`tried`] on the same bytes: the
//!    text opened with that call is that table, and leaves nothing open. [`edits`] has the changes of
//!    the file that a call needs before it, and [`others`] the tables by another mark or below a title.
//!
//! An answer is left out by a mark that a program or the text itself writes, never because another
//! is more likely (`docs/spec/graph-semantics.md` § 2.3).
//!
//! What this holds, the cells and the names of the header, is [`Held`] before it is there. The rest
//! is less than a block: the places of 101 records, and a line of facts for each of the first
//! [`grid::COLUMNS`] columns.

mod arrow;
mod edits;
mod ends;
mod first;
mod grid;
mod lists;
mod mark;
mod others;
mod reading;
mod roles;
mod settled;
mod table;
mod tried;
mod value;
mod ways;

use super::format::Format;
use super::head::Head;
use super::missing::is_none;
use super::names::name_bytes;
use super::parse::{EXCERPT, each_field};
use super::tuning::Tuning;
use super::{
    FirstLine, Header, IdType, LEAST_ROWS, Layout, OnInvalid, TextError, TextOptions, widen,
};
use crate::text::options::position;
use first::{Said, first_line, is_of_names, is_short, names_ends, under_title};
use grid::{Body, Grid, ROWS, records};
use mark::{Asked, NoMark, Signs, starts_with_colons, those_of};
use roles::{AskedFor, last_position};
use settled::First;
use table::Table;
use tried::{Offer, is_table, offered};
use value::is_word;

pub(crate) use ends::{Answer, Answers, Has, Passed, answers, is_of_no_nodes};
pub(super) use grid::{Cell, count};
pub(super) use mark::MARKS;
pub use others::Failed;
pub(super) use others::others;
pub(crate) use reading::SHOWN;
pub use reading::{Call, Claim, Edit, NoEnd, Open, Question, Reading, RowNames, Tables, Top};
pub(super) use settled::Settled;

/// What the settling of a layout holds: each byte is reserved before it is there.
pub(super) struct Held<'h> {
    reserve: &'h mut dyn FnMut(u64) -> Result<(), TextError>,
    bytes: u64,
    /// The bytes of a page, as the allocator of the budget has them.
    page: u64,
}

impl std::fmt::Debug for Held<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl<'h> Held<'h> {
    /// `reserve` changes what is reserved to so many bytes in all, in pages of `page` bytes.
    pub(super) fn new(reserve: &'h mut dyn FnMut(u64) -> Result<(), TextError>, page: u64) -> Self {
        Self {
            reserve,
            bytes: 0,
            page,
        }
    }

    fn bytes(&self) -> u64 {
        self.bytes
    }

    fn take(&mut self, more: u64) -> Result<(), TextError> {
        self.back_to(self.bytes + more)
    }

    fn back_to(&mut self, bytes: u64) -> Result<(), TextError> {
        (self.reserve)(bytes)?;
        self.bytes = bytes;
        Ok(())
    }
}

/// The first bytes of a text, after its head.
#[derive(Clone, Debug)]
pub(super) struct Text<'a> {
    pub(super) sample: &'a [u8],
    /// Whether they are all of it.
    pub(super) complete: bool,
    /// Whether the file says that its two columns are nodes of two types.
    pub(super) declares_types: bool,
    pub(super) head: Head,
    /// Whether a value was met where the first rows have none: that a column has no value, or that
    /// each row ends with a mark, is then no sign.
    pub(super) has_late_value: bool,
    pub(super) tuning: &'a Tuning,
}

/// Whether `sample`, the start of a longer text after its head, holds two whole records: a
/// header and a row, or two rows.
pub(super) fn holds_a_row(sample: &[u8], delimiter: super::Delimiter, tuning: &Tuning) -> bool {
    those_of(delimiter)
        .into_iter()
        .all(|mark| records(sample, false, mark, 2, tuning).len() == 2)
}

/// The layout of `text`, as `options` ask for it.
///
/// # Errors
///
/// Why it is not read, with a [`Reading`] for each table that it may be.
pub(super) fn detect(
    text: &Text<'_>,
    options: &TextOptions,
    held: &mut Held<'_>,
) -> Result<Settled, TextError> {
    match settle(text, options, Tell::All, held)? {
        Verdict::Read(mut settled) => match settled.fault.take() {
            None => {
                let rows = settled.check_that(may_be_table, text, options, held)?;
                if is_of_title(&settled, rows, text, options, held)? {
                    settled.check_that(|_| false, text, options, held)?;
                }
                settled.layout.if_first = if_first(&settled.layout, text, options, held)?;
                Ok(*settled)
            }
            Some(fault) => Err(fault),
        },
        Verdict::Open(open) => Err(TextError::Open(open.expect("all is told"))),
        Verdict::InBrackets(refusal) => Err(refusal),
    }
}

/// [`Layout::if_first`].
fn if_first(
    layout: &Layout,
    text: &Text<'_>,
    options: &TextOptions,
    held: &mut Held<'_>,
) -> Result<Option<Box<Call>>, TextError> {
    if layout.first_line != FirstLine::Guessed {
        return Ok(None);
    }
    let plain = Call {
        header: Some(layout.header.is_none()),
        ..Call::default()
    };
    let ends = [layout.source, layout.target];
    let by_place = |(asked, at): (&Option<String>, usize)| match asked {
        Some(_) => None,
        None => Some((at + 1).to_string()),
    };
    let [source, target] = [(&options.source, ends[0]), (&options.target, ends[1])].map(by_place);
    let with_ends = Call {
        ends: [source, target],
        ..plain.clone()
    };
    for call in [plain, with_ends] {
        let found = offered(text, options, call.clone(), held)?;
        let is_it = |found: &Offer| {
            let layout = &found.then.layout;
            found.call == call && [layout.source, layout.target] == ends
        };
        if found.as_ref().is_some_and(is_it) {
            return Ok(Some(Box::new(call)));
        }
    }
    Ok(None)
}

/// Whether the first line of a table with these first `rows` is a title of another one, where the rows
/// that are not valid are left out: no read refuses them then.
fn is_of_title(
    settled: &Settled,
    rows: [u64; 2],
    text: &Text<'_>,
    options: &TextOptions,
    held: &mut Held<'_>,
) -> Result<bool, TextError> {
    // Two rows of another form may be a rule and a total.
    if options.on_invalid == OnInvalid::Refuse || is_table(rows) || rows[1] <= 2 {
        return Ok(false);
    }
    if settled.may_be_title(rows) || settled.layout.first_line != FirstLine::Guessed {
        return Ok(settled.may_be_title(rows));
    }
    let others = others(text, options, Failed::Rows, held)?;
    Ok(!others.readings.is_empty())
}

/// Whether the first rows, valid and not, may be of a table: 1 in 10 is valid at the least, or they
/// are few.
fn may_be_table([valid, invalid]: [u64; 2]) -> bool {
    valid + invalid < LEAST_ROWS || 10 * valid >= valid + invalid
}

/// How much is wanted of a text that leaves a question open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tell {
    /// Only that it does.
    Nothing,
    /// The tables that it may be by one mark, below one title.
    Tables,
    /// Every table that it may be.
    All,
}

/// What the first records of a text say.
enum Verdict {
    /// It is one table.
    Read(Box<Settled>),
    /// It may be more than one; which, where that is wanted.
    Open(Option<Box<Open>>),
    /// What separates its columns is in brackets: no call reads it, but where blanks do.
    InBrackets(TextError),
}

/// The table that `text` is, or those that it may be.
fn settle(
    text: &Text<'_>,
    options: &TextOptions,
    tell: Tell,
    held: &mut Held<'_>,
) -> Result<Verdict, TextError> {
    check_format(text)?;
    let before = held.bytes();
    let mark = match settle_mark(text, options, held)? {
        Ok(mark) => mark,
        Err(NoMark::Several(marks)) => {
            return others::by_marks(text, options, &marks, tell, held).map(Verdict::Open);
        }
        Err(NoMark::InBrackets { at, or_blanks }) => {
            let refusal =
                others::in_brackets(text, options, at, or_blanks && tell == Tell::All, held)?;
            return Ok(Verdict::InBrackets(refusal));
        }
    };
    let grid = text.grid(mark, held)?;
    let of_grid = held.bytes() - before;
    let found = settle_table(text, &grid, options, tell, held)?;
    drop(grid);
    held.back_to(match found {
        // The names of its header.
        Verdict::Read(_) => held.bytes() - of_grid,
        // Those of a refusal are less than a block.
        _ => before,
    })?;
    Ok(found)
}

/// Refuses a text that has no lines, by its bytes.
fn check_format(text: &Text<'_>) -> Result<(), TextError> {
    let carriage_returns = || TextError::Format(Format::CarriageReturns, text.head.compression);
    if text.head.carriage_returns {
        return Err(carriage_returns());
    }
    if text.sample.is_empty() {
        return Err(TextError::Empty(text.head.comments(None, None)));
    }
    if !text.sample.contains(&b'\n') && has_carriage_return(text.sample) {
        return Err(carriage_returns());
    }
    Ok(())
}

/// Whether the text `sample`, which has no `\n`, has a `\r` that is in no quoted cell and may end
/// a line. The last byte may be one that ends a last line without its `\n`.
fn has_carriage_return(sample: &[u8]) -> bool {
    let mut quoted = false;
    sample[..sample.len() - 1].iter().any(|&b| {
        quoted ^= b == b'"';
        b == b'\r' && !quoted
    })
}

impl<'a> Text<'a> {
    /// Its first records by `mark`: a header and [`ROWS`] rows.
    fn grid(&self, mark: Option<u8>, held: &mut Held<'_>) -> Result<Grid<'a>, TextError> {
        let records = records(self.sample, self.complete, mark, ROWS + 1, self.tuning);
        Grid::of(records, mark, &self.head.missing, held)
    }
}

/// The mark that separates the columns of `text`, or why none is taken.
fn settle_mark(
    text: &Text<'_>,
    options: &TextOptions,
    held: &mut Held<'_>,
) -> Result<Result<Option<u8>, NoMark>, TextError> {
    let marks = those_of(text.head.delimiter);
    let before = held.bytes();
    let mark = if let [only] = marks[..] {
        Ok(only)
    } else {
        let asked = Asked {
            // Every line may have as many fields as the last position that is asked for.
            ends: AskedFor::of(options, usize::MAX).ends,
            last: last_position(options),
        };
        let mut all = Vec::with_capacity(marks.len());
        for mark in marks {
            let grid = text.grid(mark, held)?;
            let names_ends = grid
                .row(0)
                .is_some_and(|line| names_ends(&line, asked_ends(options)));
            all.push(Signs::of(&grid, names_ends, asked));
            drop(grid);
            held.back_to(before)?;
        }
        mark::settle(all, asked)
    };
    let Ok(taken) = mark else {
        return Ok(mark);
    };
    let grid = text.grid(taken, held)?;
    let is_open = text.head.delimiter == super::Delimiter::Auto && starts_with_colons(&grid);
    drop(grid);
    held.back_to(before)?;
    Ok(match is_open {
        true => Err(NoMark::Several(vec![Some(b':'), taken])),
        false => mark,
    })
}

fn asked_ends(options: &TextOptions) -> [Option<&str>; 2] {
    [&options.source, &options.target].map(|name| name.as_deref())
}

/// The table that the records of `grid` are, or those that they may be.
fn settle_table(
    text: &Text<'_>,
    grid: &Grid<'_>,
    options: &TextOptions,
    tell: Tell,
    held: &mut Held<'_>,
) -> Result<Verdict, TextError> {
    let lines = Body { grid, first: 0 };
    let line = grid.row(0);
    if line.is_none() && !text.complete {
        return Err(TextError::FirstLineTooLong {
            line: text.head.lines + 1,
            limit: text.sample.len() - 1,
        });
    }
    let fields = line.and_then(|line| line.fields);
    let asked = AskedFor::of(options, fields.unwrap_or(usize::MAX));
    let said = Said {
        named: &asked.named,
        ends: asked.ends,
        is_only: text.complete && grid.len() == 1,
    };
    let found = what_first_is(text, options, lines, said);
    // A row by a mark, beside a word, is no header and no title.
    let is_row = !found.is_header
        && found.known == FirstLine::Sure
        && line.is_some_and(|line| line.first_values().any(is_word));
    if found.known != FirstLine::Asked
        && !is_row
        && let Some((named, at)) = under_title(lines, said)
    {
        let first = text.line(line.map_or(0, |line| line.record.line));
        let title = Question::Title {
            named,
            columns: grid.row(at).and_then(|row| row.fields).unwrap_or(named),
            line: text.line(grid.row(at).map_or(0, |row| row.record.line)),
        };
        return others::past_title(text, options, (first, title), tell, held).map(Verdict::Open);
    }
    let may_be_short = options.header != Header::Absent && !text.declares_types && !is_row;
    let is_short =
        may_be_short && line.is_some_and(|line| is_short(&line, lines.below(1), found.is_header));
    let first = match is_short && !found.is_header {
        true => First {
            is_header: true,
            known: FirstLine::Sure,
        },
        false => found,
    };
    let above = line.filter(|_| first.is_header);
    let header = above
        .map(|line| names(line.record.text, grid.mark, usize::from(is_short), held))
        .transpose()?;
    let body = lines.below(usize::from(first.is_header));
    let columns = match &header {
        Some(names) => names.len() + usize::from(is_short),
        // The first row that is not malformed says how many fields every row has.
        None => body.rows().find_map(|row| row.fields).unwrap_or(2),
    };
    let mut table = Table::new(options, (above, header), body, (columns, is_short));
    table.is_header = options.header == Header::Present
        || line.is_some_and(|line| {
            is_of_names(
                &line,
                Said {
                    is_only: false,
                    ..said
                },
            )
        });
    let is_said = options.node_types.is_some() || options.types.is_some();
    table.two_types = !options.one_set && (text.declares_types || is_said);
    table.has_late_value = text.has_late_value;
    ways::of_table(text, table, first, tell, held)
}

/// Whether the first line is a header, as the caller, the file or its words say it.
fn what_first_is(
    text: &Text<'_>,
    options: &TextOptions,
    lines: Body<'_, '_>,
    said: Said<'_>,
) -> First {
    let asked = |is_header| First {
        is_header,
        known: FirstLine::Asked,
    };
    let Some(line) = lines.all().next() else {
        return asked(false);
    };
    match options.header {
        Header::Present => return asked(true),
        Header::Absent => return asked(false),
        Header::Auto => {}
    }
    // Both types have the name of a column, and are no numbers: `1,2,5` is a row.
    let names_types = options.node_types.as_ref().is_some_and(|types| {
        let are_numbers = types.iter().all(|name| position(name).is_some());
        !are_numbers && names_ends(&line, types.each_ref().map(|name| Some(name.as_str())))
    });
    if names_types {
        return First {
            is_header: true,
            known: FirstLine::Sure,
        };
    }
    let (is_header, known) = first_line(lines, said);
    // A line is drawn under names, and a word above an end that has no value at all is one.
    let body = lines.below(1);
    let has_no_value = |at: usize| {
        let as_text = options.ids == IdType::String;
        let is_none = |cell: Cell<'_>| match as_text {
            true => cell.value.is_empty(),
            false => is_none(cell.value),
        };
        !body.is_empty() && !line.cell(at).is_none_or(is_none) && body.cells(at).all(is_none)
    };
    let is_name = lines.grid.rules[1].is_some() || said.ends.into_iter().any(has_no_value);
    if !is_header && known == FirstLine::Guessed && is_name {
        return First {
            is_header: true,
            known,
        };
    }
    // KONECT, whose files declare two types, writes no header, but a person may add one.
    if text.declares_types && !(is_header && known == FirstLine::Sure) {
        return First {
            is_header: false,
            known: FirstLine::Sure,
        };
    }
    First { is_header, known }
}

/// The names of the header `line`, once what they hold at the most is reserved: what
/// each [takes](name_bytes), of up to 3 bytes for each byte read (a byte that is not
/// UTF-8 becomes U+FFFD); and while one is made, its bytes with `""` as `"`, in a list up
/// to twice as long, and its text read as UTF-8, in a `String` up to twice as long, before
/// it is cut to its length. The list has room for so many `more`.
fn names(
    line: &[u8],
    mark: Option<u8>,
    more: usize,
    held: &mut Held<'_>,
) -> Result<Vec<String>, TextError> {
    let (mut count, mut bytes, mut longest) = (0, 0, 0);
    // A malformed line still gives the fields before the fault.
    let _ = each_field(line, mark, |field| {
        let len = field.value(line).len();
        count += 1;
        bytes += name_bytes(3 * len, held.page);
        longest = longest.max(len);
    });
    let more_names = widen(more) * name_bytes(0, held.page);
    held.take(bytes + more_names + widen(12 * longest))?;
    let mut names = Vec::with_capacity(count + more);
    let _ = each_field(line, mark, |field| {
        // A name goes in one line of the summary.
        let in_line = |b| if matches!(b, b'\n' | b'\r') { b' ' } else { b };
        let text: Vec<u8> = field.unescaped(line).map(in_line).collect();
        let mut name = String::from_utf8_lossy(&text).into_owned();
        name.shrink_to_fit();
        names.push(name);
    });
    Ok(names)
}

/// The start of a record or of a value, as a refusal shows it.
fn excerpt(record: &[u8]) -> String {
    String::from_utf8_lossy(&record[..record.len().min(EXCERPT)]).into_owned()
}
