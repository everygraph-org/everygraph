// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Text and CSV edge lists: one edge per line, read through a [`ByteSource`].
//!
//! [`TextReader::open_within`] looks at the first 64 KiB after the comments once, and settles
//! the [`Layout`]: the compression (by magic bytes), the comments, the delimiter, whether the
//! first line is a header, how many fields a row has, which columns are the source, target,
//! weight, time, type and extra columns, and how identifiers and times are written. It refuses
//! what is no table of edges. [`TextReader::read`] then parses the whole
//! input and hands each [`Batch`] of rows to a function, in parallel through
//! [`everygraph_core::par`]; it can be called again for a second pass, because a
//! `ByteSource` is re-readable.
//!
//! - **Plain text** is cut into 4 MiB chunks at page-aligned offsets. A chunk owns the
//!   records that start in it: it skips to the first of them and reads past its end up
//!   to the end of its last one. Chunk boundaries depend on the offsets only, so the
//!   batches are the same at any thread count.
//! - **gzip** (also several members, as `bgzip` writes) is inflated on one core, which
//!   is the bottleneck: inflate is many times slower than parallel parsing
//!   (`docs/FINDINGS.md`, "Reading and writing files"). The command line warns and
//!   suggests decompressing once (`docs/ux-contract.md` § 6.2).
//! - **zstd** files with several frames (as `pzstd` writes them, or several files
//!   concatenated) have their frames decoded in parallel, a group of up to 16 MiB of
//!   compressed bytes at a time, fewer where the budget does not hold them. A frame may
//!   decode to at most 16 times its size and 64 KiB there, and its decoder keep as much;
//!   the frames of a group decode to at most 256 MiB and 64 KiB together. A frame that
//!   is larger, or expands more, is decoded on one core, as is the single frame the
//!   `zstd` command writes (also with `-T`): about half the speed of gzip with the
//!   pure-Rust decoder.
//!
//! Decompressed text is parsed in 32 MiB windows, each cut where records end into 4 MiB
//! pieces that are parsed in parallel. The rows are the same as from the plain file;
//! the batch boundaries are not.
//!
//! # Lines
//!
//! Lines end with `\n` or `\r\n`; the last one may lack it. A UTF-8 byte-order mark is
//! skipped. The head of a text is the lines before its header or its first row: empty ones,
//! and comments, which start with `#` or `%` after any blanks ([`TextOptions::comments`]).
//! They are counted ([`Comments`]), and one may say the direction of the graph
//! ([`Direction`]). After the head only empty lines are skipped: a line that starts with `#`
//! is a row.
//!
//! A record is a line, or several where a quoted field holds line breaks (module `records` has
//! the rule). A quote that nothing closes costs its own line, not those after it. A record
//! longer than 1 MiB is an invalid row. Line numbers count from 1 and include the head and the
//! header, as `docs/ux-contract.md` § 6.1 asks.
//!
//! # Other files
//!
//! A file that is no table of edges is refused before the read: one of another [`Format`], by
//! its first bytes; one without a line but comments ([`TextError::Empty`]); and one of whose
//! first rows fewer than 1 in 10 are valid ([`TextError::NotATable`]).
//!
//! A Matrix Market file looks like an edge list and is not one: its line of sizes would be an
//! edge. The first line `% bip` of a KONECT file says that its two columns are nodes of two
//! types, which both count from 1 ([`Layout::node_types`]).
//!
//! # Identifiers
//!
//! `00100` and `100` are two identifiers. A column of integers is never given one that
//! starts with a zero, unless the caller asked for integers, and then it is counted
//! ([`Remarks::leading_zeros`]): in the first lines it makes the column text
//! ([`IdType::Auto`]), and after them its row is invalid ([`ProblemKind::LeadingZero`]).
//!
//! A column of `10.0` is one of integers: pandas writes them so when a value of the column is
//! missing. Each is read as the integer ([`IdsRead::decimal`]), but from 2^53, where its last
//! digits are lost: the opening is refused ([`TextError::LostDigits`]).
//!
//! # Fields
//!
//! Every row has as many fields as the header, or else as the first row: another number makes
//! it invalid. Fields are separated by one byte, or by runs of spaces and tabs
//! ([`Delimiter::Whitespace`]), where blanks at the ends of a line are no field. Blanks around
//! a field are not part of it.
//!
//! A field that starts with `"` is quoted, as RFC 4180 has it: `""` inside it is one `"`, and
//! the delimiter and line breaks may appear in it. Where tabs or blanks separate the fields,
//! whose files are often written without quotes, it is quoted only when its closing quote ends
//! it too and it holds no delimiter beside a line break, and any other field is read as it is
//! written: Wikipedia's clickstream has titles that start with `"`.
//!
//! # Times
//!
//! Whole numbers are kept as they are written, unless the caller gives their unit; dates are
//! ISO 8601, or in the format that the caller gives ([`TimeFormat`]). The first rows say which
//! of the two a column has, and a time of the other form makes its row invalid.
//!
//! # Numbers
//!
//! A weight has the marks of its country, `1.234,56` or `1,234.56`, and a currency sign beside
//! it is no part of it. The first rows say the form of the column ([`Numbers`]). Where they do
//! not, `1.500` is never read as one of its two numbers: the opening is refused when it is among
//! them ([`TextError::UnclearNumbers`]), and its row is invalid after them.
//!
//! # Invalid rows
//!
//! The whole input is always parsed and every invalid row counted ([`Summary`]). With
//! [`OnInvalid::Refuse`], the default, any invalid row makes [`TextReader::read`] return
//! [`TextError::InvalidRows`], and whatever the function made of the batches is
//! dropped; with [`OnInvalid::Skip`] the invalid rows are left out and counted. Either
//! way the first [`TextOptions::max_problems`] problems are kept, in line order, with
//! their line number, column, field span and an excerpt of the line.

mod decompress;
mod fast;
mod format;
mod head;
mod header;
mod layout;
mod missing;
mod names;
mod number;
mod options;
mod output;
mod parse;
#[cfg(feature = "native")]
mod parts;
mod records;
mod rounded;
mod time;
mod time_format;
pub(crate) mod tuning;

use std::alloc::Allocator;
use std::borrow::Cow;
use std::io::Read;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, Pages, ReadError, Reservation, index, par,
    widen,
};

pub use format::Format;
pub use header::CrossedType;
pub(crate) use header::{
    check_only, ends_of_types, of_nodes as column_of_nodes, say_direction, source_and_target,
    types_before, types_by_role, types_in_order, types_of_ends,
};
pub(crate) use layout::{Answer, Answers, Has, Passed, SHOWN, answers, is_of_no_nodes};
pub use layout::{
    Call, Claim, Edit, Failed, NoEnd, Open, Question, Reading, RowNames, Tables, Top,
};
pub(crate) use missing::add_cells;
pub use missing::{Codes, Missing, Word};
pub(crate) use names::name_bytes;
pub(crate) use names::only;
pub use names::{ColumnNames, NameTwice, UnknownColumn};
pub use number::{Decimal, Numbers, Unclear};
pub use options::{
    Comments, Compression, Delimiter, Direction, FirstLine, Header, IdType, IdsRead, Layout,
    NodeTypes, NodesLayout, OnInvalid, TextOptions, TimeUnit, Times, TypesFrom,
};
pub(crate) use options::{NoColumn, column_at, column_name, column_named, has_no_name};
pub use output::{
    Batch, ButFor, LeadingZeros, Problem, ProblemKind, Remarks, Summary, TextError, TextOutput,
};
pub(crate) use output::{
    NOT_A_TYPE, beyond_columns, no_column_left, question, same_column, table_of_nodes, type_of_node,
};
pub use parse::{Ids, Strings};
#[cfg(feature = "native")]
pub use parts::Parts;
#[cfg(feature = "native")]
use parts::{Ended, Part};
pub(crate) use rounded::is_rounded_integer;
pub(crate) use time::{moment, of_float};
pub use time_format::TimeFormat;

use crate::build::BuildError;
use crate::ids::Buf;
use crate::table::{BlockSizes, Columns, Counts as TableCounts, EdgeTable, Edges, Say, Tallies};
use head::Head;
use layout::{Held, Text};
use parse::Counts;
use records::{End, Next, Records};
use tuning::{TUNING, Tuning};

/// Gives each field of `line`, a record without its line end whose fields `delimiter` separates, to
/// `visit`, in order and without its quotes: [the rule](self#fields) of every row of a text.
///
/// # Errors
///
/// [`ProblemKind::UnclosedQuote`] and [`ProblemKind::TextAfterQuote`], for a delimiter that
/// is no tab: the fields before are given.
pub fn fields<'a>(
    line: &'a [u8],
    delimiter: u8,
    mut visit: impl FnMut(Cow<'a, [u8]>),
) -> Result<(), ProblemKind> {
    let each = |field: parse::Field| {
        visit(if field.is_escaped() {
            Cow::Owned(field.unescaped(line).collect())
        } else {
            Cow::Borrowed(field.value(line))
        });
    };
    match parse::each_field(line, Some(delimiter), each) {
        Ok(_) => Ok(()),
        Err((kind, _)) => Err(kind),
    }
}

/// Where the record at the start of `text` ends, after its line break, its fields separated by
/// `delimiter`: [the rule](self#lines) of every row of a text, but for records of at most
/// `longest` bytes. `None` when it is longer, or when `text`, which goes to the end of the input
/// when it is `whole`, does not hold those bytes and does not say it.
#[must_use]
pub fn record_end(text: &[u8], delimiter: u8, longest: usize, whole: bool) -> Option<usize> {
    let records = Records {
        limit: longest,
        ..Records::of_lines(Some(delimiter))
    };
    match records.end(text, whole) {
        End::At(end) if text[..end].trim_suffix(b"\n").len() <= longest => Some(end),
        _ => None,
    }
}

/// The integer that the identifier `id` is when a program wrote it as a decimal, `10` of `10.0`;
/// `None` for another, and from 2^53, where its last digits are lost.
#[must_use]
pub fn integer_of(id: &str) -> Option<&str> {
    let decimal = parse::decimal_id(id.as_bytes()).filter(|decimal| !decimal.is_lost)?;
    id.get(..decimal.digits)
}

/// The weight that the text `b` gives, as a field of a weight column does, and whether it has more
/// digits than that keeps.
pub(crate) fn weight_of(b: &[u8]) -> Option<(f64, bool)> {
    let weight = parse::float(b).ok()?;
    Some((weight, rounded::is_rounded(b, weight)))
}

/// The time that the text `b` gives, as a field of a time column read as `times` does, and whether a
/// digit of it is dropped.
pub(crate) fn time_of(b: &[u8], times: Times) -> Option<(i64, bool)> {
    let time = time::parse(b, times).ok()?;
    Some((time, time::is_truncated(b, times)))
}

/// Whether the text `b` is a date, or a time of one.
pub(crate) fn is_date(b: &[u8]) -> bool {
    time::written(b) == Some(time::Written::Date)
}

/// Bytes looked at by [`TextReader::open_within`], unless they hold no row whole.
const SAMPLE: usize = 64 << 10;

/// Of the first rows, as many at the least say whether the text is a table of edges.
const LEAST_ROWS: u64 = 10;

/// What an input is read in for the plan of its build: the first lines of a text and the names
/// of its header, then the buffers of a block and the identifiers of the first one.
pub(crate) const SAMPLED: &str = "first rows of the input";

/// The holder of what writes the plain copy of a compressed text.
const DECOMPRESSION: &str = "decompression";

/// What the names of the header are reserved as in the budget of a build.
pub(crate) const HEADER: &str = "column names";

/// What scratch on a file system held in memory is reserved as (`docs/ux-contract.md`
/// P-18): the plain copy of a compressed input first.
pub(crate) const SCRATCH_IN_MEMORY: &str = "scratch held in memory";

const ONE: NonZeroUsize = NonZeroUsize::MIN;

/// The blocks that a plan samples of a text of `blocks` blocks, in increasing order: the
/// first, and the middle one, since rows sorted by an identifier have its run in one.
pub(crate) fn sampled_blocks(blocks: usize) -> impl Iterator<Item = usize> {
    (0..blocks.min(2)).map(move |k| k * (blocks / 2))
}

/// A text edge list ready to be read, once or several times.
#[derive(Debug)]
pub struct TextReader<S> {
    source: S,
    layout: Layout,
    plan: parse::CompiledLayout,
    /// Offset, in the decompressed text, of the first line after the head and the header.
    data_start: u64,
    /// Lines before it.
    lines_before: u64,
    first_rows: [u64; 2],
    max_problems: usize,
    tuning: Tuning,
    /// The budget the reader was opened within.
    memory: Memory,
    /// What the names of the layout's header hold, in the budget that the reader was opened in
    /// or in that of its build.
    names: Mutex<Reservation>,
    /// What the header's names hold.
    header_bytes: u64,
    /// The most that decompressing the source has held at once: while its layout was
    /// settled, and since. 0 for plain text.
    decoder: AtomicU64,
    /// The most that its first lines and the names of its header took together.
    first_lines: u64,
    /// The plain text of a compressed source, once it was written.
    copy: Option<PlainCopy<S>>,
    starts: Mutex<Starts>,
}

/// What a [`TextReader`] holds for as long as it lives: a build reserves it in its own
/// budget, and its plan counts it in every stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReaderBytes {
    /// The names of the header.
    pub header: u64,
    /// The plain copy of the source, which is in the scratch of its build before that starts.
    pub copy: u64,
    /// Whether that scratch is held in memory.
    pub in_memory: bool,
}

impl ReaderBytes {
    /// What the scratch holds in memory before the build; `None` for scratch on a disk.
    pub(crate) fn scratch(&self) -> Option<u64> {
        self.in_memory.then_some(self.copy)
    }
}

/// The plain text of a compressed source, decompressed once
/// ([`TextReader::decompress_into`]), from which a reader reads its blocks
/// ([`TextReader::read_copy`]).
#[derive(Debug)]
pub struct PlainCopy<S> {
    /// The text: all of it, or its length with the blocks a plan samples.
    pub(crate) source: S,
    /// Whether all of the text is there.
    pub(crate) whole: bool,
    /// The bytes of the text.
    pub(crate) bytes: u64,
    /// Whether it is on a file system held in memory, where a build holds these bytes.
    pub(crate) in_memory: bool,
    /// What it reserves now.
    pub(crate) held: Reservation,
}

impl<S> PlainCopy<S> {
    /// The text.
    pub fn into_source(self) -> S {
        self.source
    }

    /// The same copy, its source made another by `f`.
    #[cfg(feature = "native")]
    pub(crate) fn map<T>(self, f: impl FnOnce(S) -> T) -> PlainCopy<T> {
        PlainCopy {
            source: f(self.source),
            whole: self.whole,
            bytes: self.bytes,
            in_memory: self.in_memory,
            held: self.held,
        }
    }
}

/// The start of a text, after its head: what its layout is settled from.
struct Start {
    /// The first bytes, after those of the head.
    sample: Buf<u8>,
    held: Reservation,
    /// Whether they are all of the text.
    complete: bool,
    declares_types: bool,
    head: Head,
    /// Where the sample starts in the text: after the lines that the head passes over, however many
    /// they are.
    start: u64,
    /// What decompresses the text holds.
    decoder: u64,
}

impl Start {
    fn text<'a>(&'a self, tuning: &'a Tuning) -> Text<'a> {
        Text {
            sample: &self.sample,
            complete: self.complete,
            declares_types: self.declares_types,
            head: self.head.clone(),
            has_late_value: false,
            tuning,
        }
    }

    /// Reads the start of `source`; `dimacs` is whether it is a DIMACS file, where that is known.
    fn read<S: ByteSource + Sync>(
        source: &S,
        options: &TextOptions,
        tuning: Tuning,
        memory: &Memory,
        dimacs: Option<bool>,
    ) -> Result<Self, TextError> {
        let compression = decompress::detect(source)?;
        let pages = memory.pages();
        let reserve = |bytes: u64| {
            memory
                .reserve(SAMPLED, MemoryKind::Anonymous, bytes)
                .map_err(TextError::Budget)
        };
        // Plain text is read as it is, without the reader's buffer of a whole read.
        let mut reader = match compression {
            Compression::None => None,
            _ => Some(decompress::reader(source, compression, 0, memory)?),
        };
        let room = |want: usize| -> Buf<u8> {
            let mut sample = Vec::new_in(pages.allocator());
            sample.reserve_exact(want + 1);
            sample
        };
        // One byte more than is wanted is read, to know whether the text goes on.
        let more = |reader: &mut Option<Box<dyn decompress::Decompressed + '_>>,
                    sample: &mut Buf<u8>,
                    start: u64,
                    want: usize| {
            match reader {
                Some(reader) => decompress::fill(reader, sample, want + 1, compression)?,
                None => {
                    let at = start + widen(sample.len());
                    let end = source.len().min(start + widen(want + 1));
                    extend_from(source, at, end, sample)?;
                }
            }
            Ok::<bool, TextError>(sample.len() <= want)
        };
        let mut want = SAMPLE;
        let mut held = reserve(widen(want + 1))?;
        let mut sample = room(want);
        let mut complete = more(&mut reader, &mut sample, 0, want)?;
        if let Some(format) = format::of(&sample) {
            return Err(TextError::Format(format, compression));
        }
        let mut search = format::Dimacs::default();
        let start = sample.strip_prefix(format::BOM).unwrap_or(&sample);
        let mut found = dimacs.or_else(|| search.read(start, complete));
        if found.is_none() {
            // Its comments go on after the sample: they are read up to the line after them, and
            // the text once more when it is no such file.
            let _held = reserve(widen(SAMPLE + 1))?;
            let mut at = widen(sample.len());
            let mut piece = room(SAMPLE);
            while found.is_none() {
                piece.clear();
                let complete = more(&mut reader, &mut piece, at, SAMPLE)?;
                at += widen(piece.len());
                found = search.read(&piece, complete);
            }
            if reader.take().is_some() {
                reader = Some(decompress::reader(source, compression, 0, memory)?);
            }
            sample.clear();
            complete = more(&mut reader, &mut sample, 0, want)?;
        }
        if found == Some(true) {
            return Err(TextError::Format(Format::Dimacs, compression));
        }
        let text = sample.strip_prefix(format::BOM).unwrap_or(&sample);
        let declares_types = options.comments && format::declares_types(text);
        let mut start = widen(sample.len() - text.len());
        drop_first(&mut sample, index(start));
        if start > 0 && !complete {
            // As much of the text as without the mark.
            complete = more(&mut reader, &mut sample, start, want)?;
        }
        let mut head = Head::new(options, compression);
        // Past `SAMPLE` until it holds a header and a row whole, up to two of the longest
        // lines.
        let most = SAMPLE.max(2 * tuning.max_line);
        loop {
            let looked_at = &sample[..sample.len().min(want)];
            let passed = head.pass(looked_at, complete, want == most);
            drop_first(&mut sample, passed);
            start += widen(passed);
            if complete || head.carriage_returns {
                break;
            }
            if passed == 0 {
                if want == most || layout::holds_a_row(&sample[..want], head.delimiter, &tuning) {
                    break;
                }
                want = (2 * want).min(most);
                // The sample read and the room it is copied to, both held until it is.
                let more = reserve(widen(want + 1))?;
                let mut larger = room(want);
                larger.extend_from_slice(&sample);
                sample = larger;
                held = more;
            }
            complete = more(&mut reader, &mut sample, start, want)?;
        }
        sample.truncate(want);
        Ok(Self {
            sample,
            held,
            complete,
            declares_types,
            head,
            start,
            decoder: reader.map_or(0, |reader| reader.held()),
        })
    }
}

impl<S: ByteSource + Sync> TextReader<S> {
    /// Looks at the start of `source` and settles its [`Layout`]. The sample it is
    /// settled from is in the pages of `memory` and reserved there, and with it what a
    /// compressed source is decompressed through and the names of a header. All is given
    /// back before it returns, but what the names hold: the reader keeps them in its
    /// [`Layout`], and keeps that reserved until it is dropped or
    /// [`release`](Self::release)d.
    ///
    /// # Errors
    ///
    /// [`TextError::Read`] or [`TextError::Damaged`] if the first bytes cannot be read,
    /// [`TextError::Budget`] when `memory` does not hold the sample or what the source is
    /// decompressed through; [`TextError::Format`], [`TextError::Empty`],
    /// [`TextError::FirstLineTooLong`] or [`TextError::NotATable`] for a file that is no
    /// table of edges; [`TextError::UnknownColumn`], [`TextError::NoHeader`] or
    /// [`TextError::BeyondColumns`] if a column asked for does not exist,
    /// [`TextError::SameColumn`] if one is asked for as both ends, and
    /// [`TextError::NoColumnLeft`] if other roles leave fewer than two; and
    /// [`TextError::FractionOfTime`] or [`TextError::UnitOfDates`] when the times lack their
    /// unit, or take none.
    pub fn open_within(
        source: S,
        options: &TextOptions,
        memory: &Memory,
    ) -> Result<Self, TextError> {
        Self::open_tuned(source, options, TUNING, memory)
    }

    /// [`open_within`](Self::open_within) of a text that it has opened before, so that it is
    /// of no other [`Format`]. What looks like the comments of a DIMACS file is not read again
    /// to its end: it may be a whole table whose first column is `c`.
    ///
    /// # Errors
    ///
    /// As [`open_within`](Self::open_within).
    pub fn open_again(
        source: S,
        options: &TextOptions,
        memory: &Memory,
    ) -> Result<Self, TextError> {
        Self::settle(source, options, TUNING, memory, Some(false))
    }

    /// The other tables that `source`, a text that it has opened before, may be, where it `failed` as
    /// the `options` ask for it.
    ///
    /// # Errors
    ///
    /// As [`open_within`](Self::open_within).
    pub fn others(
        source: &S,
        options: &TextOptions,
        memory: &Memory,
        failed: Failed,
    ) -> Result<Tables, TextError> {
        let start = Start::read(source, options, TUNING, memory, Some(false))?;
        let mut names = memory
            .reserve(SAMPLED, MemoryKind::Anonymous, 0)
            .map_err(TextError::Budget)?;
        let mut resize = |bytes: u64| names.try_resize(bytes).map_err(TextError::Budget);
        layout::others(
            &start.text(&TUNING),
            options,
            failed,
            &mut Held::new(&mut resize, memory.pages().rounding().page),
        )
    }

    pub(crate) fn open_tuned(
        source: S,
        options: &TextOptions,
        tuning: Tuning,
        memory: &Memory,
    ) -> Result<Self, TextError> {
        Self::settle(source, options, tuning, memory, None)
    }

    /// Opens `source`; `dimacs` is whether it is a DIMACS file, where that is known.
    fn settle(
        source: S,
        options: &TextOptions,
        tuning: Tuning,
        memory: &Memory,
        dimacs: Option<bool>,
    ) -> Result<Self, TextError> {
        let start = Start::read(&source, options, tuning, memory, dimacs)?;
        let mut names = memory
            .reserve(SAMPLED, MemoryKind::Anonymous, 0)
            .map_err(TextError::Budget)?;
        // With the most that its cells and the names could hold; what else is held here is less
        // than a block.
        let mut most = 0;
        let mut resize = |bytes: u64| {
            most = bytes.max(most);
            names.try_resize(bytes).map_err(TextError::Budget)
        };
        let page = memory.pages().rounding().page;
        let mut held = Held::new(&mut resize, page);
        let found = layout::detect(&start.text(&tuning), options, &mut held)?;
        let first_lines = start.held.bytes() + most;
        let layout = found.layout;
        // Of the most that the names could hold, what they hold stays reserved.
        let header = layout.header.iter().flatten();
        let kept = header.map(|name| name_bytes(name.len(), page)).sum();
        names.try_resize(kept).map_err(TextError::Budget)?;
        let plan = parse::CompiledLayout::new(&layout, options, &tuning);
        let data_start = start.start + widen(found.data);
        let decoder = AtomicU64::new(start.decoder);
        drop(start);
        Ok(Self {
            source,
            layout,
            plan,
            data_start,
            lines_before: found.lines_before,
            first_rows: found.first_rows,
            max_problems: options.max_problems,
            tuning,
            memory: memory.clone(),
            header_bytes: names.bytes(),
            names: Mutex::new(names),
            decoder,
            first_lines,
            copy: None,
            starts: Mutex::new(Starts::new(data_start)),
        })
    }

    /// Gives back to its budget what the reader reserved of what it [holds](EdgeTable::holds),
    /// until the build that it is read by [holds it](EdgeTable::hold_in). The names stay counted,
    /// in a budget without a limit; a copy held in memory is of the scratch, which the build
    /// reserves.
    #[expect(
        clippy::missing_panics_doc,
        reason = "a budget without a limit refuses nothing"
    )]
    pub fn release(&mut self) {
        self.hold_in(&Memory::unlimited())
            .expect("a budget without a limit");
        if let Some(copy) = &mut self.copy {
            copy.held = Reservation::empty(&self.memory, SCRATCH_IN_MEMORY, MemoryKind::Anonymous);
        }
    }

    /// What the reader holds for as long as it lives.
    #[must_use]
    pub fn holds(&self) -> ReaderBytes {
        ReaderBytes {
            header: self.header_bytes,
            copy: self.copy.as_ref().map_or(0, |copy| copy.bytes),
            in_memory: self.copy.as_ref().is_some_and(|copy| copy.in_memory),
        }
    }

    /// Reads the text from `copy` from here on, in the layout that was settled from the
    /// source: the copy is not opened again, and holds no more than its text.
    pub fn read_copy(&mut self, copy: PlainCopy<S>) {
        self.copy = Some(copy);
    }

    /// Whether the source is compressed and the reader has no whole copy of its text.
    #[must_use]
    pub fn compressed(&self) -> bool {
        self.layout.compression != Compression::None && !self.copy.as_ref().is_some_and(|c| c.whole)
    }

    /// What the text is read from in blocks: the source, or the copy of its text.
    fn text(&self) -> &S {
        self.copy.as_ref().map_or(&self.source, |copy| &copy.source)
    }

    /// The bytes of the text; of a compressed source whose text was not decompressed yet,
    /// the bytes of the source.
    #[must_use]
    pub fn text_len(&self) -> u64 {
        self.text().len()
    }

    /// The bytes of the source, compressed where it is.
    pub(crate) fn source_bytes(&self) -> u64 {
        self.source.len()
    }

    /// What [`open_within`](Self::open_within) settled.
    #[must_use]
    pub const fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The [layout](Self::layout) as the message of a refusal keeps it, with the names of its ends
    /// and the first ones; what else the reader holds is given back.
    #[must_use]
    pub fn into_layout(mut self) -> Layout {
        *self.layout.of_refusal()
    }

    /// Of the first rows, those that are valid and those that are not.
    #[must_use]
    pub const fn first_rows(&self) -> [u64; 2] {
        self.first_rows
    }

    /// The source.
    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }

    /// What is done with rows that cannot be read.
    #[must_use]
    pub const fn on_invalid(&self) -> OnInvalid {
        self.layout.on_invalid
    }

    /// Counts of a whole read, before any part: those of the head and the header.
    fn collector<T>(&self) -> Collector<T> {
        let mut out = Collector::new(self.lines_before, self.max_problems);
        out.summary.remarks.comments = self.layout.comments.lines;
        // Those above the header are of no part.
        if let Some((line, above @ 1..)) = self.layout.rules {
            out.summary.remarks.rules = above;
            out.summary.remarks.first_rule = Some(line);
        }
        out.summary.remarks.missing_cells = self.plan.missing.uncounted();
        out
    }

    /// Bytes of text in a block, the last excepted.
    #[must_use]
    pub const fn block_bytes(&self) -> usize {
        self.tuning.chunk
    }

    #[cfg(feature = "test-hooks")]
    pub(crate) fn open_with_chunk(
        source: S,
        options: &TextOptions,
        chunk: usize,
    ) -> Result<Self, TextError> {
        // Lines of a few fields, and pieces of a few rows, so that tests cross their
        // boundaries.
        let tuning = Tuning {
            chunk,
            step: chunk.min(TUNING.step),
            max_line: chunk.clamp(256, TUNING.max_line),
            piece_rows: 3,
            ..TUNING
        };
        Self::open_tuned(source, options, tuning, &Memory::unlimited())
    }

    /// The same reader, whose rows the general parser alone reads.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn without_fast_rows(mut self) -> Self {
        self.plan.without_fast_rows();
        self
    }

    /// Parses every row and calls `f` on each batch, possibly in parallel; returns what
    /// `f` returned, in input order, and the counts. The text and the batches are on the
    /// heap, in no budget; what decompresses the source is in the reader's.
    ///
    /// # Errors
    ///
    /// [`TextError::Read`] or [`TextError::Damaged`] if the bytes cannot be read,
    /// [`TextError::Budget`] if the budget does not hold what decompresses them, and
    /// [`TextError::InvalidRows`] under [`OnInvalid::Refuse`] if any row is invalid, and always
    /// if every one is (the whole input is read first, so that the count is exact).
    pub fn read<T, F>(&self, f: F) -> Result<TextOutput<T>, TextError>
    where
        T: Send,
        F: Fn(Batch) -> T + Send + Sync,
    {
        let mut out = self.collector();
        match self.layout.compression {
            Compression::None => self.read_plain(&f, &mut out)?,
            compression => {
                let mut reader = self.decompressed(self.tuning.zstd_group, &self.memory)?;
                decompress::skip(&mut reader, self.data_start, compression)?;
                self.read_stream(&mut reader, compression, &f, &mut out)?;
            }
        }
        let (batches, summary) = out.finish();
        let summary = summary.checked(self.on_invalid())?;
        Ok(TextOutput { batches, summary })
    }

    fn read_plain<T, F>(&self, f: &F, out: &mut Collector<T>) -> Result<(), TextError>
    where
        T: Send,
        F: Fn(Batch) -> T + Send + Sync,
    {
        let count = self.blocks_of(self.text_len())?;
        let parts = par::map_ranges(count, ONE, |range| self.parse_block(range.start, f));
        for part in parts {
            part?.into_iter().for_each(|part| out.push(part));
        }
        Ok(())
    }

    /// Number of chunks of a text of `len` bytes.
    fn blocks_of(&self, len: u64) -> Result<usize, TextError> {
        let chunk = widen(self.tuning.chunk);
        let count = len.div_ceil(chunk).saturating_sub(self.data_start / chunk);
        // More chunks than fit in memory cannot be indexed anyway.
        Ok(usize::try_from(count).map_err(|_| oversized(len))?)
    }

    /// Parses chunk `block` of a plain-text source, `f` called on each batch.
    fn parse_block<T>(
        &self,
        block: usize,
        f: &impl Fn(Batch) -> T,
    ) -> Result<Vec<PartOutput<T>>, TextError> {
        let mut buf = Vec::with_capacity(self.text_bytes());
        let (segment, tail) = self.block_text(block, &mut buf)?;
        Ok(self.parse(&buf[segment], tail.map(|t| &buf[t]), f))
    }

    /// The parts of `text` and `overlong` ([`parse::CompiledLayout::parse`]), in batches of at most
    /// a piece's rows, `f` called on each.
    fn parse<T>(
        &self,
        text: &[u8],
        overlong: Option<&[u8]>,
        f: &impl Fn(Batch) -> T,
    ) -> Vec<PartOutput<T>> {
        let mut parts = Vec::new();
        let most = self.tuning.piece_rows;
        self.plan
            .parse(text, overlong, most, |part| parts.push(part.into_output(f)));
        parts
    }

    /// Reads the text of chunk `block` into `buf`, as [`chunk_records`](Self::chunk_records)
    /// does.
    fn block_text<A: Allocator>(
        &self,
        block: usize,
        buf: &mut Vec<u8, A>,
    ) -> Result<(Range<usize>, Option<Range<usize>>), ReadError> {
        let Range { start, end } = self.chunk_range(block);
        self.chunk_records(block, start..end, buf)
    }

    /// The bytes of the text whose records chunk `block` of it holds: those that start there.
    pub(crate) fn chunk_range(&self, block: usize) -> Range<u64> {
        self.chunk_of(self.text_len(), block)
    }

    /// The bytes whose records chunk `block` of a text of `len` bytes holds.
    fn chunk_of(&self, len: u64, block: usize) -> Range<u64> {
        let chunk = widen(self.tuning.chunk);
        let k = self.data_start / chunk + widen(block);
        (k * chunk).max(self.data_start)..((k + 1) * chunk).min(len)
    }

    /// What [`chunk_records`](Self::chunk_records) reads of the chunks that a plan samples
    /// ([`sampled_blocks`]) of the source's text, `len` bytes long: a copy of these parts
    /// alone, for a text whose copy `in_memory` does not fit `memory`, which holds the parts
    /// until [`release`](Self::release). The source is decompressed up to the last of them;
    /// `None` when `stopped` ended that.
    ///
    /// # Errors
    ///
    /// As [`decompress_into`](Self::decompress_into).
    #[cfg(feature = "native")]
    pub(crate) fn sampled_copy(
        &self,
        len: u64,
        memory: &Memory,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<PlainCopy<Parts>>, TextError> {
        let mut held = Reservation::empty(memory, SAMPLED, MemoryKind::Anonymous);
        let mut parts = Vec::new();
        for block in sampled_blocks(self.blocks_of(len)?) {
            let Range { start, end } = self.chunk_of(len, block);
            let start = start - u64::from(start > self.data_start);
            parts.push(Part::new(start, end, &mut held)?);
        }
        let mut at = 0;
        let copied = self.decompress_into(memory, true, |piece, _| {
            if stopped() {
                return Err(Ended::Stopped);
            }
            let mut whole = true;
            for part in &mut parts {
                whole &= part.take(at, piece, len, &self.tuning, &mut held)?;
            }
            at += widen(piece.len());
            if whole { Err(Ended::Whole) } else { Ok(()) }
        });
        match copied {
            Err(Ended::Stopped) => return Ok(None),
            Err(Ended::Text(e)) => return Err(e),
            Ok(()) | Err(Ended::Whole) => {}
        }
        Ok(Some(PlainCopy {
            source: Parts { len, parts },
            whole: false,
            bytes: len,
            in_memory: true,
            held,
        }))
    }

    /// The most bytes [`chunk_records`](Self::chunk_records) reads: a chunk and the byte
    /// before it, then the rest of its last line in steps, up to the longest line.
    pub(crate) const fn text_bytes(&self) -> usize {
        self.tuning.chunk + 1 + self.tuning.max_line + self.tuning.step
    }

    /// Buffers to read blocks in with [`read_block_into`](Self::read_block_into), the
    /// text's from `pages`.
    #[must_use]
    pub fn block_buffers(&self, pages: Pages) -> BlockBuffers {
        let rows = self.tuning.piece_rows;
        let mut text = Vec::new_in(pages.allocator());
        text.reserve_exact(self.text_bytes());
        BlockBuffers {
            text,
            part: self.plan.partial(rows, self.tuning.max_line),
        }
    }

    /// The most bytes the problems of a block hold ([`Pieces::tally`]): at most one for
    /// each line that is not blank, and [`TextOptions::max_problems`].
    #[must_use]
    pub fn problems_bytes(&self) -> u64 {
        // A line that is not blank holds a byte and its end.
        self.plan.problems_bytes(widen(self.text_bytes()) / 2 + 1)
    }

    /// The most pieces of a block ([`Pieces`]) beyond one for each
    /// [`BlockSizes::batch_rows`] of its rows: its last one, and those that end
    /// where a column of strings has no room for the next line. Such a piece and the
    /// one after it hold more text than the longest line, and a block holds at most
    /// the text of [`block_memory`](Self::block_memory).
    #[must_use]
    pub fn block_pieces(&self) -> usize {
        if self.plan.string_columns() == 0 {
            1
        } else {
            1 + 2 * (self.text_bytes().div_ceil(self.tuning.max_line) - 1)
        }
    }

    /// The bytes [`BlockBuffers`] hold: the most text of a block, the rows of a piece, each
    /// column of strings with room for the longest line, and the fields of a line up to the
    /// last column used.
    #[must_use]
    pub fn block_memory(&self) -> u64 {
        let piece = self
            .plan
            .partial_bytes(self.tuning.piece_rows, self.tuning.max_line);
        widen(self.text_bytes()) + piece
    }

    /// Reads block `block` of a plain-text source into `buffers`, whose rows
    /// [`Pieces`] then parses piece by piece: in no more memory than the buffers hold,
    /// whatever the block's lines.
    ///
    /// # Errors
    ///
    /// [`TextError::Read`] if the bytes cannot be read.
    ///
    /// # Panics
    ///
    /// If the source is compressed, or `block` is not below [`blocks`](Self::blocks).
    pub fn read_block_into<'b>(
        &self,
        block: usize,
        buffers: &'b mut BlockBuffers,
    ) -> Result<Pieces<'_, 'b>, TextError> {
        self.check_block(block)?;
        let (segment, overlong) = self.block_text(block, &mut buffers.text)?;
        let part = &mut buffers.part;
        part.counts = Counts::default();
        part.say = Say::All(None);
        Ok(Pieces {
            plan: &self.plan,
            buffers,
            segment,
            overlong,
            rows: 0,
        })
    }

    fn check_block(&self, block: usize) -> Result<(), TextError> {
        let blocks = self.blocks()?;
        assert!(
            blocks.is_some_and(|b| block < b),
            "block {block} of a source with {blocks:?} blocks"
        );
        Ok(())
    }

    /// The number of blocks of a plain text, which [`read_block_into`](Self::read_block_into)
    /// reads one at a time; `None` for a compressed source, which can only be read whole,
    /// until the reader has a copy of its text ([`read_copy`](Self::read_copy)). Blocks are the
    /// chunks [`read`](Self::read) hands out, cut by offsets only, so they are the same
    /// at any thread count.
    ///
    /// # Errors
    ///
    /// [`TextError::Read`] for a source with more chunks than this platform can count.
    pub fn blocks(&self) -> Result<Option<usize>, TextError> {
        if self.layout.compression != Compression::None && self.copy.is_none() {
            return Ok(None);
        }
        self.blocks_of(self.text_len()).map(Some)
    }

    /// The counts of a whole read from the tallies of every block, in block order, as
    /// [`read`](Self::read) returns them.
    ///
    /// # Errors
    ///
    /// [`TextError::InvalidRows`] under [`OnInvalid::Refuse`] if any row is invalid, and always
    /// if every one is.
    pub fn summarize(
        &self,
        tallies: impl IntoIterator<Item = Tally>,
    ) -> Result<Summary, TextError> {
        let mut out = self.collector::<()>();
        for tally in tallies {
            out.push(tally.0);
        }
        let (_, summary) = out.finish();
        summary.checked(self.on_invalid())
    }

    /// The decompressed bytes of the source, read within `memory`, `group` compressed bytes
    /// of zstd frames in parallel at a time.
    fn decompressed(
        &self,
        group: u64,
        memory: &Memory,
    ) -> Result<Box<dyn decompress::Decompressed + '_>, TextError> {
        decompress::reader(&self.source, self.layout.compression, group, memory)
    }

    /// Gives the whole decompressed text, header and comments included, to `write`, a piece at a
    /// time: a plain copy that [`TextReader::open_within`] reads with the same layout and the same
    /// line numbers, in blocks; with each piece the bytes of the source read since the one before
    /// it. What it holds is reserved in `memory`: with `streamed` no more than a piece and one
    /// decoder, whatever `memory` has free, for a caller who keeps the text there too.
    ///
    /// # Errors
    ///
    /// [`TextError::Read`] or [`TextError::Damaged`] if the source cannot be read,
    /// [`TextError::Budget`] if `memory` does not hold what decompresses it, and the
    /// first error of `write`.
    pub fn decompress_into<E: From<TextError>>(
        &self,
        memory: &Memory,
        streamed: bool,
        mut write: impl FnMut(&[u8], u64) -> Result<(), E>,
    ) -> Result<(), E> {
        const PIECE: usize = decompress::READ_BLOCK;
        let _held = memory
            .reserve(
                decompress::DECOMPRESSION,
                MemoryKind::Anonymous,
                widen(PIECE),
            )
            .map_err(TextError::Budget)?;
        let group = if streamed { 0 } else { self.tuning.zstd_group };
        let source = decompress::Counted::new(&self.source);
        let mut reader = decompress::reader(&source, self.layout.compression, group, memory)?;
        let mut piece = Vec::with_capacity(PIECE);
        loop {
            decompress::fill(&mut reader, &mut piece, PIECE, self.layout.compression)?;
            if streamed {
                self.decoder.fetch_max(reader.held(), Ordering::Relaxed);
            }
            if piece.is_empty() {
                return Ok(());
            }
            write(&piece, source.taken())?;
            piece.clear();
        }
    }

    /// Reads the records that start in `start..end`, which is chunk `block`, into `buf`. Returns
    /// the range of `buf` that holds whole records, and the start of a last one too long to
    /// read whole.
    fn chunk_records<A: Allocator>(
        &self,
        block: usize,
        Range { start, end }: Range<u64>,
        buf: &mut Vec<u8, A>,
    ) -> Result<(Range<usize>, Option<Range<usize>>), ReadError> {
        let text = self.text();
        let len = text.len();
        let records = self.records();
        let lead = u64::from(start > self.data_start);
        read_into(text, start - lead, end, buf)?;
        let mut first = 0;
        if lead > 0 {
            match find(b'\n', buf) {
                Some(k) if k + 1 < buf.len() => first = k + 1,
                _ => return Ok((0..0, None)),
            }
            if !records.is_start(buf, first, end == len) {
                let at = self.first_record(block, buf)?;
                if at >= end {
                    return Ok((0..0, None));
                }
                read_into(text, at, end, buf)?;
                first = 0;
            }
        }
        if end == len {
            return Ok((first..buf.len(), None));
        }
        let (mut last, mut at, upto) = (first, end, buf.len());
        loop {
            match records.next(buf, last, upto, at == len) {
                Next::Start(next) => return Ok((first..next, None)),
                Next::AfterLong(long) => return Ok((first..long, Some(long..buf.len()))),
                Next::After(record) => last = record,
            }
            let next = (at + widen(self.tuning.step)).min(len);
            extend_from(text, at, next, buf)?;
            at = next;
        }
    }

    /// The rule that ends the records of the text. A copy of parts of it has no byte before
    /// them and few after, and is only sampled: there each line is a record.
    fn records(&self) -> Records {
        Records {
            quoted: self.copy.as_ref().is_none_or(|copy| copy.whole),
            ..self.plan.records
        }
    }

    /// Where the first record that starts in chunk `block` or after it is, by the text before
    /// it, which is read into `buf`. A place past the end of the chunk may be before that of
    /// the record.
    fn first_record<A: Allocator>(
        &self,
        block: usize,
        buf: &mut Vec<u8, A>,
    ) -> Result<u64, ReadError> {
        let Range { start, end } = self.chunk_range(block);
        for window in [self.tuning.step, self.tuning.chunk] {
            let from = start.saturating_sub(widen(window)).max(self.data_start);
            let whole = self.read_around(from, start, buf)?;
            let known = (from == self.data_start).then_some(0);
            let sure = (self.records()).sure_start(buf, index(start - from), whole);
            if let Some(sure) = sure.or(known) {
                return self.follow(from, sure, start, end, buf);
            }
        }
        let mut starts = self.starts.lock().unwrap_or_else(PoisonError::into_inner);
        starts.of(block, |block, from| {
            let start = self.chunk_range(block).start;
            if from >= start {
                return Ok(from);
            }
            self.read_around(from, start, buf)?;
            self.follow(from, 0, start, self.text_len(), buf)
        })
    }

    /// Reads the text into `buf` from `from` until the longest record that starts before `to`
    /// is there; whether that is to its end.
    fn read_around<A: Allocator>(
        &self,
        from: u64,
        to: u64,
        buf: &mut Vec<u8, A>,
    ) -> Result<bool, ReadError> {
        let len = self.text_len();
        let end = len.min(to + widen(self.tuning.max_line) + 1);
        read_into(self.text(), from, end, buf)?;
        Ok(end == len)
    }

    /// Where the first record at `at` or after it starts, from the one at `record` of `buf`,
    /// which holds the text from `from` as [`read_around`](Self::read_around) left it; `upto`
    /// when that is before the end of a record that is too long.
    fn follow<A: Allocator>(
        &self,
        from: u64,
        record: usize,
        at: u64,
        upto: u64,
        buf: &mut Vec<u8, A>,
    ) -> Result<u64, ReadError> {
        let len = self.text_len();
        let mut end = from + widen(buf.len());
        let next = (self.records()).next(buf, record, index(at - from), end == len);
        if let Next::Start(start) = next {
            return Ok(from + widen(start));
        }
        while end < upto {
            let next = (end + widen(self.tuning.chunk)).min(upto);
            read_into(self.text(), end, next, buf)?;
            if let Some(k) = find(b'\n', buf) {
                return Ok(end + widen(k) + 1);
            }
            end = next;
        }
        Ok(upto)
    }

    fn read_stream<T, F>(
        &self,
        reader: &mut dyn Read,
        compression: Compression,
        f: &F,
        out: &mut Collector<T>,
    ) -> Result<(), TextError>
    where
        T: Send,
        F: Fn(Batch) -> T + Send + Sync,
    {
        let tuning = self.tuning;
        let mut buf: Vec<u8> = Vec::new();
        // Inside a line found too long, whose end has not been read yet.
        let mut skipping = false;
        loop {
            let want = tuning.window.max(buf.len() + tuning.step);
            let before = buf.len();
            let mut limited = (&mut *reader).take(widen(want - before));
            decompress::read_all(&mut limited, &mut buf, compression)?;
            let eof = buf.len() < want;
            if skipping {
                match find(b'\n', &buf[before..]) {
                    Some(k) => {
                        buf.drain(..before + k + 1);
                        skipping = false;
                    }
                    None => {
                        buf.clear();
                        if eof {
                            return Ok(());
                        }
                        continue;
                    }
                }
            }
            let records = self.plan.records;
            let cut = match records.next(&buf, 0, buf.len(), eof) {
                Next::Start(end) => end,
                Next::AfterLong(record) | Next::After(record) => record,
            };
            if cut == 0 {
                if eof {
                    return Ok(());
                }
                if buf.len() > tuning.max_line {
                    self.parse(&[], Some(&buf), f)
                        .into_iter()
                        .for_each(|part| out.push(part));
                    buf.clear();
                    skipping = true;
                }
                continue;
            }
            let pieces = split_records(&buf[..cut], records, tuning.piece);
            let parts = par::map_ranges(pieces.len() - 1, ONE, |range| {
                self.parse(&buf[pieces[range.start]..pieces[range.start + 1]], None, f)
            });
            for part in parts.into_iter().flatten() {
                out.push(part);
            }
            buf.drain(..cut);
            if eof && buf.is_empty() {
                return Ok(());
            }
        }
    }
}

/// Boundaries of pieces of about `size` bytes that end where a record of `text`, whole
/// records, does.
fn split_records(text: &[u8], records: Records, size: usize) -> Vec<usize> {
    let mut bounds = vec![0];
    let mut at = 0;
    while at < text.len() {
        at = match records.next(text, at, text.len().min(at + size), true) {
            Next::Start(next) => next,
            Next::AfterLong(_) | Next::After(_) => text.len(),
        };
        bounds.push(at);
    }
    bounds
}

/// Where the first record of the last chunks asked for starts, in a text that says it nowhere
/// but at its start ([`records`]): each from the one before, so that the text is followed once
/// for a whole read, whatever the threads that ask.
#[derive(Debug)]
struct Starts {
    /// That of the first chunk.
    first: u64,
    last: usize,
    /// That of chunk `k` is at `k % Self::KEPT`.
    at: [u64; Self::KEPT],
}

impl Starts {
    /// More than the threads that read the chunks of a text at once.
    const KEPT: usize = 256;

    const fn new(data_start: u64) -> Self {
        Self {
            first: data_start,
            last: 0,
            at: [data_start; Self::KEPT],
        }
    }

    /// That of chunk `block`; `next` gives that of a chunk from that of the one before.
    fn of(
        &mut self,
        block: usize,
        mut next: impl FnMut(usize, u64) -> Result<u64, ReadError>,
    ) -> Result<u64, ReadError> {
        if block + Self::KEPT <= self.last {
            (self.last, self.at[0]) = (0, self.first);
        }
        while self.last < block {
            let start = next(self.last + 1, self.at[self.last % Self::KEPT])?;
            self.last += 1;
            self.at[self.last % Self::KEPT] = start;
        }
        Ok(self.at[block % Self::KEPT])
    }
}

/// The memory one block is read in ([`TextReader::read_block_into`]): its text and the
/// rows of one piece. Made once by [`TextReader::block_buffers`] and kept from block to
/// block, it holds [`TextReader::block_memory`] bytes and never grows.
#[derive(Debug)]
pub struct BlockBuffers {
    text: Buf<u8>,
    part: parse::Partial,
}

#[cfg(feature = "test-hooks")]
impl BlockBuffers {
    /// Bytes held, with the room reserved: [`TextReader::block_memory`] at any time.
    pub(crate) fn held(&self) -> u64 {
        widen(self.text.capacity()) + self.part.heap_bytes()
    }
}

/// The rows of one block, piece by piece ([`TextReader::read_block_into`]).
#[derive(Debug)]
pub struct Pieces<'r, 'b> {
    plan: &'r parse::CompiledLayout,
    buffers: &'b mut BlockBuffers,
    /// The text not parsed yet.
    segment: Range<usize>,
    /// A last line too long to have been read whole.
    overlong: Option<Range<usize>>,
    rows: u64,
}

impl Pieces<'_, '_> {
    /// The same rows, whose tally has what `say` asks for.
    fn saying(self, say: Say) -> Self {
        self.buffers.part.say = say;
        self
    }

    /// The valid rows of the next piece, in input order; `None` after the last.
    ///
    /// # Panics
    ///
    /// Never: a line that fits [`TextReader::block_memory`] fits an empty piece.
    #[expect(
        clippy::should_implement_trait,
        reason = "each piece borrows the buffers, which `Iterator` cannot express"
    )]
    pub fn next(&mut self) -> Option<&Batch> {
        let BlockBuffers { text, part } = &mut *self.buffers;
        parse::truncate(&mut part.batch, 0);
        while part.batch.is_empty() && !self.segment.is_empty() {
            let parsed = self.plan.parse_lines(&text[self.segment.clone()], part);
            assert!(parsed > 0, "a line fits an empty piece");
            self.segment.start += parsed;
        }
        if part.batch.is_empty() {
            if let Some(overlong) = self.overlong.take() {
                self.plan.overlong(part, &text[overlong]);
            }
            return None;
        }
        self.rows += widen(part.batch.len());
        Some(&part.batch)
    }

    /// The tally of the block, once its rows are read.
    #[must_use]
    pub fn tally(mut self) -> Tally {
        while self.next().is_some() {}
        let mut counts = std::mem::take(&mut self.buffers.part.counts);
        // No room beyond its problems: what [`BlockSizes::tally`] counts.
        counts.problems.shrink_to_fit();
        Tally(PartOutput {
            value: None,
            rows: self.rows,
            counts,
        })
    }
}

/// The lines, rows and problems of one block ([`Pieces::tally`]), for
/// [`TextReader::summarize`].
#[derive(Debug)]
pub struct Tally(PartOutput<()>);

impl Tally {
    /// Valid rows of the block.
    #[must_use]
    pub fn rows(&self) -> u64 {
        self.0.rows
    }
}

impl crate::table::Tally for Tally {
    type Problem = Problem;

    fn rows(&self) -> u64 {
        Self::rows(self)
    }

    fn reject(&mut self, rows: u64) {
        self.0.rows -= rows;
        self.0.counts.invalid += rows;
    }

    fn problems(&mut self) -> &mut Vec<Problem> {
        &mut self.0.counts.problems
    }
}

/// The position of a row is `block << 32 | row`: a block of 4 MiB holds fewer than 2^32 rows.
impl<S: ByteSource + Sync> EdgeTable for TextReader<S> {
    type Buffers = BlockBuffers;
    type Tally = Tally;

    fn columns(&self) -> Columns {
        self.layout().into()
    }

    fn blocks(&self) -> Result<usize, BuildError> {
        Self::blocks(self)?.ok_or(BuildError::Compressed)
    }

    fn first_row(&self, block: usize) -> u64 {
        widen(block) << 32
    }

    fn block_sizes(&self) -> BlockSizes {
        BlockSizes {
            name: "text blocks in flight",
            memory: self.block_memory(),
            pages: widen(self.text_bytes()),
            coded: 0,
            batch_rows: widen(self.tuning.piece_rows),
            batches: widen(self.block_pieces()),
            tally: widen(size_of::<Option<Tally>>()) + self.plan.missing_bytes(),
            problems: self.problems_bytes(),
            kept: self.plan.problems_bytes(self.text_len() / 2 + 1),
        }
    }

    fn holds(&self) -> ReaderBytes {
        Self::holds(self)
    }

    fn hold_in(&self, memory: &Memory) -> Result<(), InsufficientBudget> {
        let names = memory.reserve(HEADER, MemoryKind::Anonymous, self.header_bytes)?;
        *self.names.lock().unwrap_or_else(PoisonError::into_inner) = names;
        Ok(())
    }

    /// A row is at least `0 0` and a line end, so a text of `b` bytes holds at most `b / 2 + 1`
    /// identifiers.
    fn ids_at_most(&self) -> u64 {
        self.text_len() / 2 + 1
    }

    /// The bytes of its text.
    fn share(&self, block: usize, _: u64) -> (u64, u64) {
        let all = self.text_len() - self.chunk_range(0).start;
        (self.bytes_of(block), all)
    }

    fn input_bytes(&self) -> u64 {
        let compressed = self.copy.as_ref().map_or(0, |_| self.source_bytes());
        compressed + self.text_len()
    }

    fn bytes_of(&self, block: usize) -> u64 {
        let part = self.chunk_range(block);
        part.end - part.start
    }

    /// Its first lines, or [`decompress_into`](Self::decompress_into) of a compressed source:
    /// its piece, beside the most that decompressing it is known to have held at once.
    fn opening(&self) -> (&'static str, u64) {
        let first_lines = self.first_lines.saturating_sub(self.header_bytes);
        if self.layout.compression == Compression::None {
            return (SAMPLED, first_lines);
        }
        let copy = widen(decompress::READ_BLOCK) + self.decoder.load(Ordering::Relaxed);
        (DECOMPRESSION, first_lines.max(copy))
    }

    fn tallies(&self, blocks: usize) -> Tallies<Tally> {
        Tallies::new(blocks, self.max_problems)
    }

    fn buffers(&self, memory: &Memory) -> BlockBuffers {
        self.block_buffers(memory.pages())
    }

    fn read_block<E: From<BuildError>>(
        &self,
        block: usize,
        buffers: &mut BlockBuffers,
        say: Say,
        mut each: impl FnMut(Edges<'_>) -> Result<(), E>,
    ) -> Result<Tally, E> {
        let pieces = self.read_block_into(block, buffers);
        let mut pieces = pieces
            .map_err(|e| BuildError::from(e).of_block())?
            .saying(say);
        while let Some(batch) = pieces.next() {
            each(batch.edges())?;
        }
        Ok(pieces.tally())
    }

    fn summarize(&self, tallies: impl Iterator<Item = Tally>) -> Result<TableCounts, BuildError> {
        let summary = Self::summarize(self, tallies)?;
        Ok(TableCounts {
            rows: summary.rows,
            node_rows: 0,
            invalid_nodes: 0,
            invalid_rows: summary.invalid_rows,
            remarks: summary.remarks,
        })
    }
}

/// The output of one part: what `f` made of its batch, and its counts.
#[derive(Debug)]
struct PartOutput<T> {
    /// `None` for a part without valid rows: `f` is not called on empty batches.
    value: Option<T>,
    rows: u64,
    counts: Counts,
}

impl parse::Partial {
    fn into_output<T>(self, f: &impl Fn(Batch) -> T) -> PartOutput<T> {
        PartOutput {
            rows: widen(self.batch.len()),
            value: (!self.batch.is_empty()).then(|| f(self.batch)),
            counts: self.counts,
        }
    }
}

/// Puts the parts together in input order: absolute line numbers, totals, and the
/// first problems.
struct Collector<T> {
    batches: Vec<T>,
    summary: Summary,
    max_problems: usize,
}

impl<T> Collector<T> {
    fn new(lines_before: u64, max_problems: usize) -> Self {
        Self {
            batches: Vec::new(),
            summary: Summary {
                lines: lines_before,
                ..Summary::default()
            },
            max_problems,
        }
    }

    fn push(&mut self, part: PartOutput<T>) {
        let (summary, counts) = (&mut self.summary, part.counts);
        let base = summary.lines + 1;
        let room = self.max_problems - summary.problems.len();
        let more = counts.problems.len().min(room);
        grow_within(&mut summary.problems, more, self.max_problems);
        let problems = counts.problems.into_iter().take(room);
        summary.problems.extend(problems.map(|mut problem| {
            problem.line += base;
            problem
        }));
        summary.lines += counts.lines;
        summary.rows += part.rows;
        summary.invalid_rows += counts.invalid;
        summary.leading_zeros += counts.leading_zeros;
        summary.but_for += counts.but_for;
        summary.remarks.add(counts.remarks, base);
        add_cells(&mut summary.remarks.missing_cells, &counts.missing_cells);
        self.batches.extend(part.value);
    }

    fn finish(self) -> (Vec<T>, Summary) {
        (self.batches, self.summary)
    }
}

/// Makes room in `v` for `more` items, `len + more` at most `most`: twice the room it had,
/// at least 4, and never more than `most` ([`problems_bytes`] counts it).
pub(crate) fn grow_within<T>(v: &mut Vec<T>, more: usize, most: usize) {
    let needed = v.len() + more;
    if needed > v.capacity() {
        let room = needed.max(2 * v.capacity()).max(4).min(most);
        v.reserve_exact(room - v.len());
    }
}

/// The most bytes that the problems of `rows` rows hold, of which `most` are kept: each with the
/// `text` bytes of what it says, in a list with room for its block too (`Tallies`), that grows by
/// [`grow_within`]. While it does, the list before is beside the one that takes its place.
pub(crate) fn problems_bytes<P>(rows: u64, most: usize, text: usize) -> u64 {
    let most = widen(most);
    let problems = most.min(rows);
    let slots = most.min(problems.saturating_mul(2).max(4));
    let slot = widen(size_of::<(usize, P)>());
    problems
        .saturating_mul(widen(text) + slot)
        .saturating_add(slots.saturating_mul(slot))
}

fn oversized(len: u64) -> ReadError {
    ReadError::Backend(format!("a source of {len} bytes is too large for this platform").into())
}

/// Replaces the contents of `buf` with the bytes `start..end` of `source`.
fn read_into<A: Allocator>(
    source: &impl ByteSource,
    start: u64,
    end: u64,
    buf: &mut Vec<u8, A>,
) -> Result<(), ReadError> {
    let n = usize::try_from(end - start).map_err(|_| oversized(end - start))?;
    // Resized, not cleared: the bytes are overwritten, so only growth is zeroed.
    buf.resize(n, 0);
    source.read_at(start, buf)
}

fn extend_from<A: Allocator>(
    source: &impl ByteSource,
    start: u64,
    end: u64,
    buf: &mut Vec<u8, A>,
) -> Result<(), ReadError> {
    let n = usize::try_from(end - start).map_err(|_| oversized(end - start))?;
    let old = buf.len();
    buf.resize(old + n, 0);
    source.read_at(start, &mut buf[old..])
}

/// `n` with a comma between each three digits, as the surfaces write a count.
fn digits(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, digit) in digits.char_indices() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Drops the first `n` bytes of `buf`, which keeps its room.
fn drop_first<A: Allocator>(buf: &mut Vec<u8, A>, n: usize) {
    buf.copy_within(n.., 0);
    buf.truncate(buf.len() - n);
}

fn find(byte: u8, haystack: &[u8]) -> Option<usize> {
    fast::find_any([byte], haystack)
}
