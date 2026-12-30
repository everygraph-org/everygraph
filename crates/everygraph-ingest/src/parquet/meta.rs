// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The footer of a Parquet file: its schema and the column chunks of the columns read
//! (`parquet.thrift` of Apache Parquet, `FileMetaData`). Every vector and string is
//! reserved in the ledger before it grows, and every size it holds is checked against
//! the file.

use everygraph_core::{ByteSource, InsufficientBudget, Memory, MemoryKind, Reservation, widen};

use super::pages::most_from;
use super::thrift::{Input, Malformed, ty};
use super::{ParquetError, TABLE, invalid, unsupported};

/// `PAR1`, at both ends of a file.
pub(super) const MAGIC: &[u8; 4] = b"PAR1";
/// `PARE`: a footer encrypted with Parquet modular encryption.
const ENCRYPTED: &[u8; 4] = b"PARE";

/// Physical types (`Type` in `parquet.thrift`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Physical {
    Boolean,
    Int32,
    Int64,
    Int96,
    Float,
    Double,
    ByteArray,
    /// With its length in bytes.
    Fixed(usize),
}

impl Physical {
    fn of(code: i32, type_length: Option<i32>) -> Result<Self, ParquetError> {
        Ok(match code {
            0 => Self::Boolean,
            1 => Self::Int32,
            2 => Self::Int64,
            3 => Self::Int96,
            4 => Self::Float,
            5 => Self::Double,
            6 => Self::ByteArray,
            7 => Self::Fixed(
                type_length
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(|| invalid("a fixed-length column has no valid length"))?,
            ),
            _ => return Err(invalid("a column has an unknown physical type")),
        })
    }

    /// The fewest bytes a value takes in the plain encoding, or `None` for booleans (a
    /// bit each, and never in a dictionary).
    pub(super) const fn plain_bytes(self) -> Option<usize> {
        match self {
            Self::Boolean => None,
            Self::Int32 | Self::Float | Self::ByteArray => Some(4),
            Self::Int64 | Self::Double => Some(8),
            Self::Int96 => Some(12),
            Self::Fixed(n) => Some(n),
        }
    }

    /// Its code in `parquet.thrift`.
    const fn code(self) -> i32 {
        match self {
            Self::Boolean => 0,
            Self::Int32 => 1,
            Self::Int64 => 2,
            Self::Int96 => 3,
            Self::Float => 4,
            Self::Double => 5,
            Self::ByteArray => 6,
            Self::Fixed(_) => 7,
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Boolean => "BOOLEAN",
            Self::Int32 => "INT32",
            Self::Int64 => "INT64",
            Self::Int96 => "INT96",
            Self::Float => "FLOAT",
            Self::Double => "DOUBLE",
            Self::ByteArray => "BYTE_ARRAY",
            Self::Fixed(_) => "FIXED_LEN_BYTE_ARRAY",
        }
    }
}

/// The unit of a timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unit {
    Millis,
    Micros,
    Nanos,
}

/// What the logical and converted types of a column say about its values, as far as
/// this reader uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Logical {
    /// Nothing, or a signed integer.
    Plain,
    /// Unsigned integers.
    Unsigned,
    /// Text.
    String,
    /// Values whose bytes are their identity: an enumeration, JSON, BSON.
    Bytes,
    /// A UUID.
    Uuid,
    /// A timestamp in a unit since the epoch.
    Timestamp(Unit),
    /// Days since the epoch.
    Date,
    /// A logical type this reader does not convert, and whose equal values may differ
    /// in their bytes or are numbers (decimal, half float, time of day, interval, …).
    Other,
}

/// The columns of a file: those at the top of its schema, and then those that the names of its
/// folders give (`day=2024-03-01`).
#[derive(Debug)]
pub(super) struct Columns {
    pub(super) names: Vec<String>,
    /// The ledger's count of the names, which a table keeps.
    pub(super) held: Reservation,
    /// Those of the schema: `None` for a group, a nested column, which this reader does not read.
    pub(super) leaves: Vec<Option<Leaf>>,
}

/// A column of values: what decoding it needs.
#[derive(Clone, Copy, Debug)]
pub(super) struct Leaf {
    /// Its position among all the leaves of the schema, the order of a row group's
    /// column chunks.
    pub(super) index: usize,
    pub(super) physical: Physical,
    pub(super) logical: Logical,
    pub(super) optional: bool,
    /// A `repeated` column: a list, which this reader does not read.
    pub(super) repeated: bool,
}

impl Leaf {
    /// Whether its values are UUIDs, of 16 bytes each.
    pub(super) fn is_uuid(self) -> bool {
        self.logical == Logical::Uuid && self.physical == Physical::Fixed(16)
    }

    /// Whether it and `other`, both of identifiers in bytes, are of one type. A UUID is only beside
    /// another, or text: bytes that nothing says to be text are read as they are, and it as its text,
    /// so that one UUID in both would be two nodes.
    pub(super) fn is_of_type(self, other: Self) -> bool {
        self.is_uuid() == other.is_uuid()
            || [self, other]
                .iter()
                .all(|leaf| leaf.logical == Logical::String || leaf.is_uuid())
    }
}

/// Compression codecs (`CompressionCodec` in `parquet.thrift`) that pages may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Codec {
    Uncompressed,
    Snappy,
    Gzip,
    Zstd,
}

/// The column chunk of a column read, in one row group.
#[derive(Clone, Copy, Debug)]
pub(super) struct Chunk {
    /// Byte range in the file, checked to lie inside it.
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) codec: Codec,
    /// Values, as many as the row group has rows (a flat column).
    pub(super) values: u64,
}

/// A row group: its rows, and the chunks of the columns read, in the order of
/// [`Footer::read`].
#[derive(Debug)]
pub(super) struct RowGroup {
    pub(super) rows: u64,
}

/// What the reader keeps of a footer.
#[derive(Debug)]
pub(super) struct Footer {
    pub(super) columns: Columns,
    pub(super) row_groups: Vec<RowGroup>,
    /// `row_groups.len() × read.len()` chunks, row group after row group.
    pub(super) chunks: Vec<Chunk>,
    /// The columns read.
    pub(super) read: Vec<usize>,
    /// The ledger's count of the lists above, but for the names.
    pub(super) held: Reservation,
    /// The most that reading it held, with its bytes.
    pub(super) most: u64,
    pub(super) sizes: Sizes,
}

/// What the row groups of a footer are in all.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Sizes {
    pub(super) groups: usize,
    pub(super) rows: u64,
    /// The bytes of the pages of the chunks read once they are decompressed, as it declares them.
    pub(super) decompressed: u64,
}

impl Footer {
    /// The chunk of column `slot` (an index into `read`) in row group `group`.
    pub(super) fn chunk(&self, group: usize, slot: usize) -> Chunk {
        self.chunks[group * self.read.len() + slot]
    }

    /// The leaf of column `slot`.
    pub(super) fn leaf(&self, slot: usize) -> Leaf {
        self.columns.leaves[self.read[slot]].expect("only leaves are read")
    }
}

/// What the opening of a table reserves for its footers, and its refusal for all that it takes.
pub(super) const FOOTER: &str = "Parquet footer";

/// What a refusal counts for the small lists of a file, whose sizes are not known yet.
const LISTS: u64 = 64 << 10;

/// What the opening of a file takes in all, as far as is known: the refusal of a piece of it is
/// for that, so that the budget that the second one names opens the file.
pub(super) struct Takes<'m> {
    memory: &'m Memory,
    pub(super) bytes: u64,
    /// Of that, what the table keeps, and the names of the columns, of which it keeps those of the
    /// first file.
    pub(super) kept: u64,
    pub(super) names: u64,
}

impl<'m> Takes<'m> {
    pub(super) fn new(memory: &'m Memory) -> Self {
        Self {
            memory,
            bytes: 0,
            kept: 0,
            names: 0,
        }
    }

    /// It takes `bytes` at once.
    pub(super) fn at_least(&mut self, bytes: u64) {
        self.bytes = self.bytes.max(bytes);
    }
}

/// The ledger's count of lists that grow, and the most that they took at once.
pub(super) struct Lists {
    pub(super) held: Reservation,
    pub(super) most: u64,
}

impl Lists {
    pub(super) fn new(memory: &Memory, purpose: &'static str) -> Self {
        Self {
            held: Reservation::empty(memory, purpose, MemoryKind::Anonymous),
            most: 0,
        }
    }

    pub(super) fn try_grow(&mut self, bytes: u64) -> Result<(), InsufficientBudget> {
        self.held.try_grow(bytes)?;
        self.most = self.most.max(self.held.bytes());
        Ok(())
    }

    /// Makes room in `v` for `more` elements, and for twice what it has at the least: that is
    /// reserved before the vector takes it, beside what it moves its elements from.
    pub(super) fn make_room<T>(
        &mut self,
        v: &mut Vec<T>,
        more: usize,
    ) -> Result<(), InsufficientBudget> {
        let (needed, before) = (v.len() + more, v.capacity());
        if needed > before {
            let room = needed.max(2 * before);
            let bytes = |elements: usize| widen(elements) * widen(size_of::<T>());
            self.try_grow(bytes(room))?;
            v.reserve_exact(room - v.len());
            self.held.shrink(bytes(before));
        }
        Ok(())
    }
}

/// Grows `v` by one element within `lists`.
fn push<T>(lists: &mut Lists, v: &mut Vec<T>, x: T) -> Result<(), InsufficientBudget> {
    if v.is_empty() {
        lists.make_room(v, 4)?;
    }
    lists.make_room(v, 1)?;
    v.push(x);
    Ok(())
}

/// The bytes of the footer of `source`, its length checked against the file's, and the
/// offset where it starts. The buffer is reserved in `held` before it is allocated.
fn footer_bytes(
    source: &impl ByteSource,
    held: &mut Reservation,
    takes: &mut Takes<'_>,
) -> Result<(Vec<u8>, u64), ParquetError> {
    let len = source.len();
    // The magic at the start, then the footer, its length and the magic again.
    let mut head = [0_u8; 4];
    if len >= 4 {
        source.read_at(0, &mut head)?;
    }
    if len < 12 {
        return Err(match &head == MAGIC {
            true => invalid("the file is too short to be Parquet"),
            false => ParquetError::NotParquet,
        });
    }
    let mut tail = [0_u8; 8];
    source.read_at(len - 8, &mut tail)?;
    if &tail[4..] == ENCRYPTED {
        return Err(unsupported("an encrypted Parquet file"));
    }
    if &head != MAGIC {
        return Err(ParquetError::NotParquet);
    }
    if &tail[4..] != MAGIC {
        return Err(invalid("the file does not end with PAR1"));
    }
    let footer = u64::from(u32::from_le_bytes(tail[..4].try_into().expect("4 bytes")));
    // parquet-mr reads the length as a signed 32-bit integer.
    if footer > i32::MAX as u64 {
        return Err(ParquetError::InvalidInput(format!(
            "the footer declares {footer} bytes, more than 2^31 - 1"
        )));
    }
    if footer > len - 12 {
        return Err(ParquetError::InvalidInput(format!(
            "the footer declares {footer} bytes and the file has {len}"
        )));
    }
    let start = len - 8 - footer;
    let n = usize::try_from(footer).map_err(|_| invalid("the footer is too large"))?;
    // The columns of its schema take little beside those of many row groups.
    takes.at_least(footer + footer / 64 + LISTS);
    held.try_grow(footer)?;
    let mut bytes = vec![0_u8; n];
    source.read_at(start, &mut bytes)?;
    Ok((bytes, start))
}

/// The columns of a file of the footer `bytes`, which is in `folders`.
fn columns(
    bytes: &[u8],
    folders: &[(String, String)],
    lists: &mut Lists,
    takes: &mut Takes<'_>,
) -> Result<Columns, ParquetError> {
    let mut found = None;
    Input::new(bytes).fields(|input, id, t| {
        if id != 2 || found.is_some() {
            return input.skip(t).map_err(ParquetError::from);
        }
        // What they take is counted before any is kept, beside the bytes of the footer.
        let mut count = 0;
        let page = takes.memory.pages().rounding().page;
        let mut of_names = (folders.iter().map(|(name, _)| name_bytes(name.len(), page))).sum();
        at_the_top(&mut input.clone(), t, |name, _| {
            count += 1;
            of_names += name_bytes(kept(name).map(str::len).sum(), page);
        })?;
        let of_leaves = widen(count) * widen(size_of::<Option<Leaf>>());
        takes.names = of_names;
        takes.at_least(widen(bytes.len()) + of_names + of_leaves + LISTS);
        let held = (takes.memory).reserve(TABLE, MemoryKind::Anonymous, of_names)?;
        let mut names = Vec::with_capacity(count + folders.len());
        let mut leaves = Vec::new();
        lists.make_room(&mut leaves, count)?;
        at_the_top(input, t, |bytes, leaf| {
            names.push(name(bytes));
            leaves.push(leaf);
        })?;
        names.extend(folders.iter().map(|(name, _)| name.clone()));
        found = Some(Columns {
            names,
            held,
            leaves,
        });
        Ok(())
    })?;
    found.ok_or_else(|| invalid(NO_TREE))
}

const NO_TREE: &str = "the schema is not a tree of columns";

/// Reads the elements of a schema (`FileMetaData.schema`, a tree in pre-order), and gives `column`
/// the name of each column at the top and its leaf, `None` for a group.
fn at_the_top<'a>(
    input: &mut Input<&'a [u8]>,
    t: u8,
    mut column: impl FnMut(&'a [u8], Option<Leaf>),
) -> Result<(), ParquetError> {
    // The columns at the top that are still to come, once the root was read; and the elements still
    // to come in the one that is read, at any depth.
    let (mut columns, mut inside) = (None, 0_u64);
    let mut leaves = 0;
    input.elements(t, |input, t| {
        let e = Element::read(input, t)?;
        let Some(left) = &mut columns else {
            columns = Some(e.children);
            return Ok::<_, ParquetError>(());
        };
        let top = inside == 0;
        if top {
            *left = left.checked_sub(1).ok_or_else(|| invalid(NO_TREE))?;
        }
        inside = inside.saturating_sub(1) + e.children;
        let leaf = if e.children > 0 {
            None
        } else {
            let physical = e
                .physical
                .ok_or_else(|| invalid("a column has no physical type"))?;
            leaves += 1;
            Some(Leaf {
                index: leaves - 1,
                physical: Physical::of(physical, e.type_length)?,
                logical: e.logical,
                optional: e.repetition == 1,
                repeated: e.repetition == 2,
            })
        };
        if top {
            column(e.name, leaf);
        }
        Ok(())
    })?;
    if columns != Some(0) || inside > 0 || leaves == 0 {
        return Err(invalid(NO_TREE));
    }
    Ok(())
}

/// The parts of a column's name, each sequence of `bytes` that is not UTF-8 replaced with U+FFFD.
fn kept(bytes: &[u8]) -> impl Iterator<Item = &str> {
    bytes.utf8_chunks().flat_map(|c| {
        let replaced = if c.invalid().is_empty() {
            ""
        } else {
            "\u{FFFD}"
        };
        [c.valid(), replaced]
    })
}

/// What the name of a column takes, of `len` bytes: from a page on, a block is whole pages of
/// `page` bytes (`everygraph_io::Heap`).
fn name_bytes(len: usize, page: u64) -> u64 {
    let len = widen(len);
    let held = if len < page {
        len
    } else {
        len.next_multiple_of(page)
    };
    held + widen(size_of::<String>())
}

/// The name of a column, which holds no more than its bytes.
fn name(bytes: &[u8]) -> String {
    let mut name = String::with_capacity(kept(bytes).map(str::len).sum());
    name.extend(kept(bytes));
    name
}

/// The fields of a `SchemaElement` this reader uses.
struct Element<'a> {
    physical: Option<i32>,
    type_length: Option<i32>,
    repetition: i32,
    name: &'a [u8],
    children: u64,
    logical: Logical,
}

impl<'a> Element<'a> {
    fn read(input: &mut Input<&'a [u8]>, t: u8) -> Result<Self, Malformed> {
        expect_struct(t)?;
        let mut e = Element {
            physical: None,
            type_length: None,
            repetition: 0,
            name: &[],
            children: 0,
            logical: Logical::Plain,
        };
        let (mut converted, mut logical) = (None, None);
        input.fields(|input, id, t| {
            match id {
                1 => e.physical = Some(input.i32(t)?),
                2 => e.type_length = Some(input.i32(t)?),
                3 => e.repetition = input.i32(t)?,
                4 => e.name = input.binary(t)?,
                5 => {
                    e.children = u64::try_from(input.i32(t)?)
                        .map_err(|_| Malformed("a group has a negative number of children"))?;
                }
                6 => converted = Some(input.i32(t)?),
                10 => logical = Some(logical_type(input, t)?),
                _ => input.skip(t)?,
            }
            Ok::<_, Malformed>(())
        })?;
        e.logical = logical.unwrap_or(match converted {
            None | Some(15..=18) => Logical::Plain,
            Some(0) => Logical::String,
            Some(4 | 19 | 20) => Logical::Bytes,
            Some(6) => Logical::Date,
            Some(9) => Logical::Timestamp(Unit::Millis),
            Some(10) => Logical::Timestamp(Unit::Micros),
            Some(11..=14) => Logical::Unsigned,
            Some(_) => Logical::Other,
        });
        Ok(e)
    }
}

fn expect_struct(t: u8) -> Result<(), Malformed> {
    if t == ty::STRUCT {
        Ok(())
    } else {
        Err(Malformed("a field has an unexpected type"))
    }
}

/// A `LogicalType` union.
fn logical_type(input: &mut Input<&[u8]>, t: u8) -> Result<Logical, Malformed> {
    expect_struct(t)?;
    let mut out = Logical::Other;
    input.fields(|input, id, t| {
        out = match id {
            1 => Logical::String,
            4 | 12 | 13 => Logical::Bytes,
            14 => Logical::Uuid,
            6 => Logical::Date,
            8 => return timestamp(input, t).map(|unit| out = unit),
            10 => return integer(input, t).map(|signed| out = signed),
            _ => Logical::Other,
        };
        input.skip(t)
    })?;
    Ok(out)
}

/// A `TimestampType`: its unit.
fn timestamp(input: &mut Input<&[u8]>, t: u8) -> Result<Logical, Malformed> {
    expect_struct(t)?;
    let mut unit = None;
    input.fields(|input, id, t| {
        if id != 2 {
            return input.skip(t);
        }
        expect_struct(t)?;
        input.fields(|input, id, t| {
            unit = match id {
                1 => Some(Unit::Millis),
                2 => Some(Unit::Micros),
                3 => Some(Unit::Nanos),
                _ => None,
            };
            input.skip(t)
        })
    })?;
    Ok(unit.map_or(Logical::Other, Logical::Timestamp))
}

/// An `IntType`: signed or not.
fn integer(input: &mut Input<&[u8]>, t: u8) -> Result<Logical, Malformed> {
    expect_struct(t)?;
    let mut signed = true;
    input.fields(|input, id, t| {
        if id == 2 {
            signed = input.bool(t)?;
            Ok(())
        } else {
            input.skip(t)
        }
    })?;
    Ok(if signed {
        Logical::Plain
    } else {
        Logical::Unsigned
    })
}

/// Reads the footer of `source`, a file in `folders`, within the memory of `takes`, and the chunks
/// of the columns that `select` picks (each a leaf), with what else `select` returns. `walk` is
/// what the table keeps of such row groups, of so many columns each, and what walking them takes,
/// beside the lists of the footer.
pub(super) fn footer<S: ByteSource, T>(
    source: &S,
    folders: &[(String, String)],
    takes: &mut Takes<'_>,
    select: impl FnOnce(&Columns) -> Result<(T, Vec<usize>), ParquetError>,
    walk: impl Fn(&Sizes, usize) -> (u64, u64),
) -> Result<(Footer, T), ParquetError> {
    let memory = takes.memory;
    let mut lists = Lists::new(memory, FOOTER);
    let mut buffer = Reservation::empty(memory, FOOTER, MemoryKind::Anonymous);
    let (bytes, data_end) = footer_bytes(source, &mut buffer, takes)?;
    let columns = columns(&bytes, folders, &mut lists, takes)?;
    let (selection, selected) = select(&columns)?;
    let mut read = Vec::new();
    let mut leaves = Vec::new();
    let mut found = Vec::new();
    for &column in &selected {
        push(&mut lists, &mut read, column)?;
        let leaf = columns.leaves[column].expect("a leaf is selected");
        push(&mut lists, &mut leaves, leaf)?;
        push(&mut lists, &mut found, None)?;
    }
    let all_leaves = columns.leaves.iter().flatten().count();
    let mut row_groups = Vec::new();
    let mut chunks = Vec::new();
    let mut sizes = Sizes::default();
    let (mut seen, mut declared) = (false, None);
    Input::new(&bytes[..]).fields(|input, id, t| {
        if id == 3 {
            declared = Some(input.i64(t)?);
            return Ok(());
        }
        if id != 4 || seen {
            return input.skip(t).map_err(ParquetError::from);
        }
        seen = true;
        // The lists have room for all of them: the walk to the schema read as many as it declares.
        let (_, groups) = input.clone().list(t)?;
        let count = groups * leaves.len();
        let of_groups = widen(groups) * widen(size_of::<RowGroup>());
        let each = of_groups + widen(count) * widen(size_of::<Chunk>());
        let with = columns.held.bytes() + lists.held.bytes() + each;
        // Where they do not fit, their sizes are still read, for the walk over them is refused too.
        let fit = lists.try_grow(each);
        if fit.is_ok() {
            row_groups.reserve_exact(groups);
            chunks.reserve_exact(count);
        }
        sizes.groups = groups;
        input.elements(t, |input, t| {
            let group = row_group(input, t, &leaves, data_end, &mut found)?;
            sizes.decompressed = sizes.decompressed.saturating_add(group.decompressed);
            if group.columns < all_leaves {
                return Err(invalid(
                    "a row group has fewer column chunks than the schema",
                ));
            }
            for chunk in &mut found {
                let chunk = chunk.take().expect("each column has its chunk");
                if chunk.values != group.rows {
                    return Err(ParquetError::InvalidInput(format!(
                        "a column chunk has {} values in a row group of {} rows",
                        chunk.values, group.rows
                    )));
                }
                if fit.is_ok() {
                    chunks.push(chunk);
                }
            }
            let rows = sizes.rows.checked_add(group.rows);
            sizes.rows = rows.ok_or_else(|| invalid("the row groups hold more than 2^64 rows"))?;
            if fit.is_ok() {
                row_groups.push(RowGroup { rows: group.rows });
            }
            Ok::<_, ParquetError>(())
        })?;
        let (kept, walked) = walk(&sizes, leaves.len());
        takes.at_least(buffer.bytes() + with + ranges_bytes(count));
        takes.at_least(with + walked);
        takes.kept = kept;
        Ok(fit?)
    })?;
    if !seen {
        return Err(invalid("the footer has no list of row groups"));
    }
    match declared.map(u64::try_from) {
        None => return Err(invalid("the footer has no number of rows")),
        Some(Err(_)) => return Err(invalid("the footer has a negative number of rows")),
        Some(Ok(declared)) if declared != sizes.rows => {
            return Err(ParquetError::InvalidInput(format!(
                "the footer declares {declared} rows and its row groups have {}",
                sizes.rows
            )));
        }
        Some(Ok(_)) => {}
    }
    let Lists { mut held, most } = lists;
    held.shrink(widen(found.capacity() * size_of::<Option<Chunk>>()));
    drop(found);
    let ranges = disjoint(&chunks, memory)?;
    let footer = Footer {
        most: buffer.bytes() + columns.held.bytes() + most.max(held.bytes() + ranges),
        columns,
        row_groups,
        chunks,
        read,
        held,
        sizes,
    };
    Ok((footer, selection))
}

/// What [`disjoint`] takes of so many `chunks`.
fn ranges_bytes(chunks: usize) -> u64 {
    widen(chunks).saturating_mul(widen(size_of::<(u64, u64)>()))
}

/// Refuses column chunks that overlap, so that each byte of the file is decoded once, and gives
/// the bytes that this took.
fn disjoint(chunks: &[Chunk], memory: &Memory) -> Result<u64, ParquetError> {
    let bytes = ranges_bytes(chunks.len());
    let _held = memory.reserve(FOOTER, MemoryKind::Anonymous, bytes)?;
    let mut ranges = Vec::with_capacity(chunks.len());
    ranges.extend(
        chunks
            .iter()
            .filter(|c| c.start < c.end)
            .map(|c| (c.start, c.end)),
    );
    ranges.sort_unstable();
    if ranges.windows(2).any(|w| w[1].0 < w[0].1) {
        return Err(invalid("two column chunks overlap"));
    }
    Ok(bytes)
}

/// What [`row_group`] read of a `RowGroup` beside its chunks.
struct GroupCounts {
    rows: u64,
    columns: usize,
    /// What the chunks read declare that their pages take once they are decompressed.
    decompressed: u64,
}

/// A `RowGroup`: puts the chunk of `leaves[i]` into `found[i]`.
fn row_group(
    input: &mut Input<&[u8]>,
    t: u8,
    leaves: &[Leaf],
    data_end: u64,
    found: &mut [Option<Chunk>],
) -> Result<GroupCounts, ParquetError> {
    expect_struct(t)?;
    let (mut rows, mut columns, mut decompressed) = (None, None, 0_u64);
    input.fields(|input, id, t| {
        match id {
            1 if columns.is_none() => {
                let mut index = 0_usize;
                input.elements(t, |input, t| {
                    let wanted = leaves.iter().position(|l| l.index == index);
                    index += 1;
                    let Some(first) = wanted else {
                        return input.skip(t).map_err(ParquetError::from);
                    };
                    let (chunk, pages) = column_chunk(input, t, leaves[first], data_end)?;
                    decompressed = decompressed.saturating_add(pages);
                    for (slot, leaf) in leaves.iter().enumerate() {
                        if leaf.index == index - 1 {
                            found[slot] = Some(chunk);
                        }
                    }
                    Ok(())
                })?;
                columns = Some(index);
            }
            3 => {
                rows = Some(
                    u64::try_from(input.i64(t)?)
                        .map_err(|_| invalid("a row group has a negative number of rows"))?,
                );
            }
            _ => input.skip(t)?,
        }
        Ok::<_, ParquetError>(())
    })?;
    if found.iter().any(Option::is_none) {
        return Err(invalid("a row group lacks the chunk of a column"));
    }
    Ok(GroupCounts {
        rows: rows.ok_or_else(|| invalid("a row group has no number of rows"))?,
        columns: columns.ok_or_else(|| invalid("a row group has no columns"))?,
        decompressed,
    })
}

/// A `ColumnChunk` of `leaf`, its byte range checked to lie before `data_end` (the
/// footer's start), and what it declares that its pages take once they are decompressed.
fn column_chunk(
    input: &mut Input<&[u8]>,
    t: u8,
    leaf: Leaf,
    data_end: u64,
) -> Result<(Chunk, u64), ParquetError> {
    expect_struct(t)?;
    let mut meta = None;
    let mut external = false;
    input.fields(|input, id, t| {
        match id {
            1 => external = true,
            3 if meta.is_none() => {
                meta = Some(column_meta(input, t)?);
                return Ok(());
            }
            _ => {}
        }
        input.skip(t)
    })?;
    if external {
        return Err(unsupported("a column chunk in another file"));
    }
    let m = meta.ok_or_else(|| unsupported("a column chunk without its metadata"))?;
    if m.physical != leaf.physical.code() {
        return Err(invalid("a column chunk's type differs from its column's"));
    }
    let codec = match m.codec {
        0 => Codec::Uncompressed,
        1 => Codec::Snappy,
        2 => Codec::Gzip,
        6 => Codec::Zstd,
        3 => return Err(ParquetError::Codec("LZO")),
        4 => return Err(ParquetError::Codec("Brotli")),
        5 | 7 => return Err(ParquetError::Codec("LZ4")),
        _ => return Err(invalid("a column chunk has an unknown compression")),
    };
    let values = u64::try_from(m.num_values)
        .map_err(|_| invalid("a column chunk has a negative number of values"))?;
    if values == 0 {
        // Nothing is read of a chunk without values, wherever it says it is.
        let none = Chunk {
            start: 0,
            end: 0,
            codec,
            values,
        };
        return Ok((none, 0));
    }
    let start = match m.dictionary_page_offset {
        Some(d) if d > 0 && d < m.data_page_offset => d,
        _ => m.data_page_offset,
    };
    let (start, end) = u64::try_from(start)
        .ok()
        .zip(u64::try_from(m.total_compressed_size).ok())
        .and_then(|(s, len)| Some((s, s.checked_add(len)?)))
        .filter(|&(s, e)| s >= 4 && e <= data_end)
        .ok_or_else(|| invalid("a column chunk lies outside the data of the file"))?;
    let chunk = Chunk {
        start,
        end,
        codec,
        values,
    };
    // No other reader refuses a file for this size: it is trusted as far as its bytes allow it.
    let decompressed = u64::try_from(m.decompressed).unwrap_or(0);
    Ok((chunk, decompressed.min(most_from(codec, end - start))))
}

/// The fields of a `ColumnMetaData` this reader uses.
struct ColumnMeta {
    physical: i32,
    codec: i32,
    num_values: i64,
    decompressed: i64,
    total_compressed_size: i64,
    data_page_offset: i64,
    dictionary_page_offset: Option<i64>,
}

fn column_meta(input: &mut Input<&[u8]>, t: u8) -> Result<ColumnMeta, Malformed> {
    expect_struct(t)?;
    let (mut physical, mut codec, mut values, mut size, mut data) = (None, None, None, None, None);
    let (mut dictionary, mut decompressed) = (None, 0);
    input.fields(|input, id, t| {
        match id {
            1 => physical = Some(input.i32(t)?),
            4 => codec = Some(input.i32(t)?),
            5 => values = Some(input.i64(t)?),
            6 => decompressed = input.i64(t)?,
            7 => size = Some(input.i64(t)?),
            9 => data = Some(input.i64(t)?),
            11 => dictionary = Some(input.i64(t)?),
            _ => input.skip(t)?,
        }
        Ok::<_, Malformed>(())
    })?;
    let missing = Malformed("column metadata lacks a required field");
    Ok(ColumnMeta {
        physical: physical.ok_or(missing)?,
        codec: codec.ok_or(missing)?,
        num_values: values.ok_or(missing)?,
        decompressed,
        total_compressed_size: size.ok_or(missing)?,
        data_page_offset: data.ok_or(missing)?,
        dictionary_page_offset: dictionary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The columns at the top of a schema are those of its tree, and elements that are no tree are
    /// refused: every schema of six elements at the most, of two children each at the most. The
    /// source of truth is the tree, read from its root down. It kills an element too few or too
    /// many, and a column inside a group taken for one at the top.
    #[test]
    fn a_schema_is_read_as_its_tree() {
        /// Reads the element at `at`, and all that is inside it.
        fn inside(children: &[u8], at: &mut usize) -> Option<()> {
            let count = *children.get(*at)?;
            *at += 1;
            (0..count).try_for_each(|_| inside(children, at))
        }
        let tree = |children: &[u8]| {
            let (mut at, mut top) = (1, Vec::new());
            for _ in 0..children[0] {
                top.push((at, children.get(at)? == &0));
                inside(children, &mut at)?;
            }
            (at == children.len() && at > 1).then_some(top)
        };
        for len in 1..=6_u8 {
            for schema in 0..3_usize.pow(len.into()) {
                let count = |at: u8| [0, 1, 2][schema / 3_usize.pow(at.into()) % 3];
                let children: Vec<u8> = (0..len).map(count).collect();
                // A list of structures: a physical type, a name of a letter, and the children.
                let mut bytes = vec![len << 4 | ty::STRUCT];
                for (at, &count) in (0..len).zip(&children) {
                    bytes.extend([0x15, 2, 0x38, 1, at, 0x15, 2 * count, 0]);
                }
                let mut top = Vec::new();
                let read = at_the_top(&mut Input::new(&bytes[..]), ty::LIST, |name, leaf| {
                    top.push((usize::from(name[0]), leaf.is_some()));
                });
                assert_eq!(read.ok().map(|()| top), tree(&children), "{children:?}");
            }
        }
    }

    #[test]
    fn a_name_that_is_not_utf8_holds_no_more_than_its_bytes() {
        for bytes in [
            &b"src"[..],
            b"a\xff\xfeb",
            b"\xe2\x82",
            b"\xf0\x9f\x98\x80!",
        ] {
            let name = name(bytes);
            assert_eq!(name, String::from_utf8_lossy(bytes));
            let len: usize = kept(bytes).map(str::len).sum();
            assert_eq!(name.capacity(), len);
        }
    }
}
