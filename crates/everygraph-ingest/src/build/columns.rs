// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The edge columns through the build (`docs/spec/eg-columns.md` § 6): what an item
//! carries, how a pair's events become its stored values, and the columns written
//! from them.
//!
//! An item is a target ([`u32`]) when the graph has no edge column, or a [`Tagged`]
//! target that also carries its row's position, weight and time. Both go through the
//! same passes; only the bytes per item and the sort key differ. A list is sorted by
//! (target, time, input order) under `duplicates="events"` and by (target, input
//! order) otherwise, so a pair's events come in their stored order and the first of
//! them is the row `collapse` keeps (`docs/spec/graph-semantics.md` § 2.3, § 2.5).

use std::io::{self, BufWriter, Write};

use everygraph_core::{ByteSink, ExactSum, Memory, MemoryKind, Reservation, widen};
use everygraph_core::{index, math::canonical};
use everygraph_format::columns::{
    ColumnSpec, ColumnType, ColumnWriter, SectionNames, TimeUnit, Values,
};
use everygraph_format::container::Writer;

use super::fill::Chunked;
use super::{BuildError, Duplicates};
use crate::ids::{Buf, Scratch};
use crate::table::{Column, Columns, Edges};
use crate::text::{self, Times};

/// What the lists of the build are made of.
pub(super) trait Item: Copy + Default + Send + Sync + 'static {
    /// The order of a node's items: target first.
    type Key: Ord;
    /// Bytes of a spill record of the item.
    const BYTES: usize;

    fn target(self) -> u32;
    fn key(self, by_time: bool) -> Self::Key;
    fn write(self, out: &mut [u8]);
    fn read(bytes: &[u8]) -> Self;
    /// Appends what the events `group` of one pair store to `values`, one vector per
    /// column of `columns`.
    fn pair(group: &[Self], columns: &[Out], values: &mut [Buf<u64>]);
}

/// An item made from an input row (module `rows`).
pub(super) trait FromRow: Item {
    /// What a row gives each of its items besides the target.
    type Payload: Copy + Default + Send + Sync + 'static;

    fn new(target: u32, payload: Self::Payload) -> Self;
    /// What row `row` of `edges` carries; `at` is its position in the input.
    fn payload(edges: &Edges<'_>, row: usize, at: u64) -> Self::Payload;
}

impl FromRow for u32 {
    type Payload = ();

    fn new(target: u32, (): ()) -> Self {
        target
    }
    fn payload(_: &Edges<'_>, _: usize, _: u64) {}
}

impl Item for u32 {
    type Key = u32;
    const BYTES: usize = 4;

    fn target(self) -> u32 {
        self
    }
    fn key(self, _: bool) -> u32 {
        self
    }
    fn write(self, out: &mut [u8]) {
        out.copy_from_slice(&self.to_le_bytes());
    }
    fn read(bytes: &[u8]) -> Self {
        Self::from_le_bytes(bytes.try_into().expect("4 bytes"))
    }
    fn pair(group: &[Self], columns: &[Out], values: &mut [Buf<u64>]) {
        // Without a weight or a time, the one column is `edges` (`duplicates="sum"`).
        for (column, out) in columns.iter().zip(values) {
            debug_assert_eq!(column.what, What::Edges);
            out.push(widen(group.len()));
        }
    }
}

/// The row of an item: its position in the input ([`EdgeTable::first_row`]), which increases
/// along the input, its weight and its time (0 for a column the graph does not have).
///
/// [`EdgeTable::first_row`]: crate::table::EdgeTable::first_row
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Row {
    pub(super) at: u64,
    pub(super) weight: f64,
    pub(super) time: i64,
}

/// A target with its row: 28 bytes, as in a spill record, without the padding that
/// aligning the row to 8 bytes would add. Fields are only read and written by value.
#[derive(Clone, Copy, Default)]
#[repr(C, packed(4))]
pub(super) struct Tagged {
    target: u32,
    row: Row,
}

const _: () = assert!(size_of::<Tagged>() == Tagged::BYTES);

impl FromRow for Tagged {
    type Payload = Row;

    fn new(target: u32, row: Row) -> Self {
        Self { target, row }
    }
    fn payload(edges: &Edges<'_>, row: usize, at: u64) -> Row {
        Row {
            at,
            weight: edges.weight.map_or(0.0, |w| w[row]),
            time: edges.time.map_or(0, |t| t[row]),
        }
    }
}

impl Item for Tagged {
    type Key = (u32, i64, u64);
    const BYTES: usize = 4 + 8 + 8 + 8;

    fn target(self) -> u32 {
        self.target
    }
    fn key(self, by_time: bool) -> Self::Key {
        let time = if by_time { self.row.time } else { 0 };
        (self.target, time, self.row.at)
    }
    fn write(self, out: &mut [u8]) {
        out[..4].copy_from_slice(&self.target.to_le_bytes());
        out[4..12].copy_from_slice(&self.row.at.to_le_bytes());
        out[12..20].copy_from_slice(&self.row.weight.to_bits().to_le_bytes());
        out[20..28].copy_from_slice(&self.row.time.to_le_bytes());
    }
    fn read(b: &[u8]) -> Self {
        let u64_at = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
        Self {
            target: u32::from_le_bytes(b[..4].try_into().expect("4 bytes")),
            row: Row {
                at: u64_at(4),
                weight: f64::from_bits(u64_at(12)),
                time: i64::from_le_bytes(u64_at(20).to_le_bytes()),
            },
        }
    }
    fn pair(group: &[Self], columns: &[Out], values: &mut [Buf<u64>]) {
        let weights = || group.iter().map(|e| e.row.weight);
        let times = || group.iter().map(|e| e.row.time);
        for (column, out) in columns.iter().zip(values) {
            match column.what {
                What::EventWeight => out.extend(weights().map(f64::to_bits)),
                What::EventTime => out.extend(times().map(bits_of)),
                What::PairSum => out.push(pair_sum(group).to_bits()),
                What::Kept => out.push(group[0].row.weight.to_bits()),
                What::KeptTime => out.push(bits_of(group[0].row.time)),
                What::Edges => out.push(widen(group.len())),
                What::First => out.push(bits_of(times().min().unwrap_or(0))),
                What::Last => out.push(bits_of(times().max().unwrap_or(0))),
            }
        }
    }
}

/// An item of the in-adjacency (module `transpose`): the target, the offset of the
/// out-adjacency's event it reverses, and the values the out-adjacency stores for that
/// event, one per column of its `N` (a per-pair value is that of the event's entry). A
/// list is sorted by (target, offset): the events of a pair keep the out-adjacency's
/// order, and the values are copied, never computed again.
#[derive(Clone, Copy)]
#[repr(C, packed(4))]
pub(super) struct Copied<const N: usize> {
    pub(super) target: u32,
    pub(super) at: u64,
    pub(super) values: [u64; N],
}

impl<const N: usize> Default for Copied<N> {
    fn default() -> Self {
        Self {
            target: 0,
            at: 0,
            values: [0; N],
        }
    }
}

impl<const N: usize> Item for Copied<N> {
    type Key = (u32, u64);
    const BYTES: usize = {
        assert!(size_of::<Self>() == 12 + 8 * N);
        12 + 8 * N
    };

    fn target(self) -> u32 {
        self.target
    }
    fn key(self, _: bool) -> Self::Key {
        (self.target, self.at)
    }
    fn write(self, out: &mut [u8]) {
        out[..4].copy_from_slice(&self.target.to_le_bytes());
        out[4..12].copy_from_slice(&self.at.to_le_bytes());
        let values = self.values;
        for (k, v) in values.iter().enumerate() {
            out[12 + 8 * k..20 + 8 * k].copy_from_slice(&v.to_le_bytes());
        }
    }
    fn read(b: &[u8]) -> Self {
        let u64_at = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
        Self {
            target: u32::from_le_bytes(b[..4].try_into().expect("4 bytes")),
            at: u64_at(4),
            values: std::array::from_fn(|k| u64_at(12 + 8 * k)),
        }
    }
    fn pair(group: &[Self], columns: &[Out], values: &mut [Buf<u64>]) {
        for (k, (column, out)) in columns.iter().zip(values).enumerate() {
            if column.per_event() {
                out.extend(group.iter().map(|e| e.values[k]));
            } else {
                out.push(group[0].values[k]);
            }
        }
    }
}

fn bits_of(time: i64) -> u64 {
    u64::from_le_bytes(time.to_le_bytes())
}

/// The exact sum of the weights of a pair's events, rounded once
/// (`docs/spec/graph-semantics.md` § 4.3).
fn pair_sum(group: &[Tagged]) -> f64 {
    match group {
        [one] => canonical(one.row.weight),
        _ => group
            .iter()
            .map(|e| e.row.weight)
            .collect::<ExactSum>()
            .value(),
    }
}

/// What a stored column holds, per event or per pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    /// Each event's weight (`"events"`).
    EventWeight,
    /// Each event's time (`"events"`).
    EventTime,
    /// The pair sum of the weights (`"events"`, `"sum"`).
    PairSum,
    /// The kept row's weight (`"collapse"`).
    Kept,
    /// The kept row's time (`"collapse"`).
    KeptTime,
    /// The rows merged into the pair (`"sum"`).
    Edges,
    /// The earliest time of the pair's rows (`"sum"`).
    First,
    /// The latest (`"sum"`).
    Last,
}

impl What {
    /// Whether each event has a value, or each entry.
    fn per_event(self) -> bool {
        matches!(self, Self::EventWeight | Self::EventTime)
    }

    /// Its column's name, from those of the weight and the time column, and `own` for a
    /// name of its own (`docs/spec/graph-semantics.md` § 2.4).
    fn name<N>(self, weight: N, time: N, own: impl FnOnce(&'static str) -> N) -> N {
        match self {
            Self::EventWeight | Self::PairSum | Self::Kept => weight,
            Self::EventTime | Self::KeptTime => time,
            Self::Edges => own("edges"),
            Self::First => own("first"),
            Self::Last => own("last"),
        }
    }

    /// Its column's type, from that of the times.
    fn ty(self, times: ColumnType) -> ColumnType {
        match self {
            Self::EventWeight | Self::PairSum | Self::Kept => ColumnType::Float64,
            Self::Edges => ColumnType::UInt64,
            Self::EventTime | Self::KeptTime | Self::First | Self::Last => times,
        }
    }
}

/// One column the build stores for an adjacency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Out {
    what: What,
    pub(super) name: String,
    ty: ColumnType,
}

impl Out {
    fn new(what: What, weight: Option<&str>, time: Option<&str>, ty: ColumnType) -> Self {
        let (weight, time) = (weight.unwrap_or_default(), time.unwrap_or_default());
        Self {
            what,
            name: what.name(weight, time, |own| own).to_owned(),
            ty,
        }
    }

    /// Its sections beside the out-adjacency.
    pub(super) fn sections(&self) -> SectionNames {
        let scope = if self.per_event() {
            "adjacency.out.event"
        } else {
            "adjacency.out.pair"
        };
        SectionNames::new(scope, &self.name)
    }

    pub(super) fn per_event(&self) -> bool {
        self.what.per_event()
    }
}

/// Rows of a column a digest reads at a time (`everygraph_format::columns`, the check of
/// its values).
const DIGEST_ROWS: u64 = 8192;

/// What the digest of a column whose layout section takes `layout` bytes holds
/// (`identity::compute`): the section read, parsed and framed, 4 times its bytes, then the
/// values of [`DIGEST_ROWS`] rows of 8 bytes, their validity bits, and 16 bytes for the
/// smallest blocks of those buffers.
pub(super) fn digest_bytes(layout: u64) -> u64 {
    4 * layout + DIGEST_ROWS * 8 + DIGEST_ROWS / 8 + 16
}

/// The bytes of the layout section of a column: a header of 80 bytes, the name padded to 8
/// bytes, and 40 bytes a batch (`docs/spec/eg-columns.md` § 4).
#[derive(Clone, Copy, Debug)]
struct ColumnLayout {
    /// The header and the name.
    header: u64,
    /// Whether each event has a value, or each entry.
    per_event: bool,
    batch_rows: u64,
}

impl ColumnLayout {
    /// Of the column of `what`, named with `name` bytes. Every type stored has 8 bytes a row.
    fn of(what: What, name: usize) -> Self {
        Self {
            header: 80 + widen(name.next_multiple_of(8)),
            per_event: what.per_event(),
            batch_rows: ColumnType::UInt64.default_batch_rows(),
        }
    }
}

/// The most columns that [`kinds`] gives.
const MOST_COLUMNS: usize = 4;

/// What a plan needs of the columns stored beside the lists: their layout sections, each
/// of a column of `rows` rows.
#[derive(Clone, Copy, Debug)]
pub(super) struct Layouts {
    layouts: [Option<ColumnLayout>; MOST_COLUMNS],
    rows: u64,
}

impl Layouts {
    fn of(columns: impl Iterator<Item = ColumnLayout>, rows: u64) -> Self {
        let mut columns = columns.fuse();
        let layouts = std::array::from_fn(|_| columns.next());
        debug_assert!(columns.next().is_none(), "more than {MOST_COLUMNS} columns");
        Self { layouts, rows }
    }

    /// The same columns, of `rows` rows.
    pub(super) fn of_rows(self, rows: u64) -> Self {
        Self { rows, ..self }
    }

    /// The bytes of each layout section.
    fn each(&self) -> impl Iterator<Item = u64> + '_ {
        let layouts = self.layouts.iter().flatten();
        layouts.map(|l| l.header + 40 * self.rows.div_ceil(l.batch_rows))
    }

    /// The bytes of the values of each column beside lists of `events` events and `entries`
    /// entries, and those of its layout section.
    pub(super) fn values(
        &self,
        events: u64,
        entries: u64,
    ) -> impl Iterator<Item = (u64, u64)> + '_ {
        let rows = move |l: &ColumnLayout| if l.per_event { events } else { entries };
        let values = self.layouts.iter().flatten().map(rows);
        values.map(|rows| rows.saturating_mul(8)).zip(self.each())
    }

    /// The number of the columns.
    pub(super) fn columns(&self) -> usize {
        self.each().count()
    }

    /// The bytes of all the layout sections.
    pub(super) fn all(&self) -> u64 {
        self.each().sum()
    }

    /// Of `columns`, each of at most `rows` rows.
    pub(super) fn of_outputs(columns: &[Out], rows: u64) -> Self {
        let layouts = columns
            .iter()
            .map(|c| ColumnLayout::of(c.what, c.name.len()));
        Self::of(layouts, rows)
    }

    /// Of the columns of [`outputs`] for a weight and a time column whose names have these
    /// bytes, each of at most `rows` rows.
    pub(super) fn of_names(
        (weight, time): (Option<usize>, Option<usize>),
        duplicates: Duplicates,
        rows: u64,
    ) -> Self {
        let kinds = kinds(weight.is_some(), time.is_some(), duplicates);
        let layouts = kinds.into_iter().map(|what| {
            let name = what.name(weight.unwrap_or(0), time.unwrap_or(0), str::len);
            ColumnLayout::of(what, name)
        });
        Self::of(layouts, rows)
    }

    /// The most the digest of one of them holds ([`digest_bytes`]): the digests are made one
    /// column at a time.
    pub(super) fn digest(self) -> u64 {
        self.each().max().map_or(0, digest_bytes)
    }
}

/// The columns stored for the weight and time of the table's `columns` under `duplicates`,
/// and the `edges` of `duplicates="sum"` (`docs/spec/eg-columns.md` § 6;
/// `docs/spec/graph-semantics.md` § 2.4): `float64` weights, and times of the type that
/// [`Times`] says, never null.
pub(super) fn outputs(columns: &Columns, duplicates: Duplicates) -> Vec<Out> {
    let name = |column: &'_ Option<Column>| column.as_ref().map(|column| column.name.clone());
    let (weight, time) = (name(&columns.weight), name(&columns.time));
    let (weight, time) = (weight.as_deref(), time.as_deref());
    let times = match columns.times {
        None | Some(Times::Numbers) => ColumnType::Int64,
        Some(Times::Since1970(text::TimeUnit::Nanoseconds)) => {
            ColumnType::Timestamp(TimeUnit::Nanosecond)
        }
        Some(Times::Since1970(_) | Times::Dates | Times::As(_)) => {
            ColumnType::Timestamp(TimeUnit::Microsecond)
        }
    };
    kinds(weight.is_some(), time.is_some(), duplicates)
        .into_iter()
        .map(|what| Out::new(what, weight, time, what.ty(times)))
        .collect()
}

/// The columns of [`outputs`] in a graph file that was built with a weight and a time column
/// of these names: each has the type of the one stored for the out-adjacency, which `stored`
/// finds by its sections.
pub(super) fn outputs_stored(
    weight: Option<&str>,
    time: Option<&str>,
    duplicates: Duplicates,
    mut stored: impl FnMut(&SectionNames) -> Result<ColumnType, BuildError>,
) -> Result<Vec<Out>, BuildError> {
    kinds(weight.is_some(), time.is_some(), duplicates)
        .into_iter()
        .map(|what| {
            let column = Out::new(what, weight, time, ColumnType::UInt64);
            let ty = stored(&column.sections())?;
            Ok(Out { ty, ..column })
        })
        .collect()
}

/// What the columns stored under `duplicates` hold, for a weight and a time column or
/// not.
fn kinds(weight: bool, time: bool, duplicates: Duplicates) -> Vec<What> {
    let (of_weight, of_time): (&[What], &[What]) = match duplicates {
        Duplicates::Events => (&[What::EventWeight, What::PairSum], &[What::EventTime]),
        Duplicates::Collapse => (&[What::Kept], &[What::KeptTime]),
        Duplicates::Sum => (&[What::PairSum], &[What::First, What::Last]),
    };
    let mut kinds = Vec::new();
    if weight {
        kinds.extend(of_weight);
    }
    if duplicates == Duplicates::Sum {
        kinds.push(What::Edges);
    }
    if time {
        kinds.extend(of_time);
    }
    kinds
}

/// A name that two of `columns` would be stored under in the same scope: a weight
/// column named `edges`, `first` or `last` under `duplicates="sum"`, or one column read
/// as both the weight and the time.
pub(super) fn clash(columns: &[Out]) -> Option<&str> {
    columns.iter().enumerate().find_map(|(i, a)| {
        let same = |b: &Out| b.name == a.name && b.per_event() == a.per_event();
        columns[..i].iter().any(same).then_some(a.name.as_str())
    })
}

/// The columns that hold the types of the nodes of another one, in every table of a graph with
/// types of node: before `node` the column `node_type`. A column of the input takes none of these
/// names in such a graph.
pub const TYPE_COLUMNS: [&str; 5] = [
    "node_type",
    "parent_type",
    "neighbor_type",
    "source_type",
    "target_type",
];

/// The first of `columns` that has a name of [`TYPE_COLUMNS`].
pub(super) fn of_types(columns: &[Out]) -> Option<&str> {
    let mut names = columns.iter().map(|column| column.name.as_str());
    names.find(|name| TYPE_COLUMNS.contains(name))
}

/// The values of each column of [`outputs`], kept in a scratch file per column as
/// they come, bucket by bucket, as little-endian `u64` (the bits of an `f64`, of an
/// `i64`, or a `u64`).
pub(super) struct Stored<W: Write> {
    files: Vec<(BufWriter<W>, u64)>,
    _buffers: Reservation,
}

/// Write buffer in front of each column file, and read buffer when it is copied.
pub(super) const COLUMN_BUFFER: usize = 64 << 10;

impl<W: Write> Stored<W> {
    pub(super) fn new<Sc: Scratch<Writer = W>>(
        columns: &[Out],
        scratch: &Sc,
        memory: &Memory,
    ) -> Result<Self, BuildError> {
        let bytes = widen(columns.len() * COLUMN_BUFFER);
        let buffers = memory.reserve("column buffers", MemoryKind::Anonymous, bytes)?;
        let files = columns
            .iter()
            .map(|_| {
                Ok((
                    BufWriter::with_capacity(COLUMN_BUFFER, scratch.create("column")?),
                    0,
                ))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            files,
            _buffers: buffers,
        })
    }

    /// Appends one bucket's values: one vector per column.
    pub(super) fn push(&mut self, values: &[Buf<u64>]) -> io::Result<()> {
        for ((file, rows), column) in self.files.iter_mut().zip(values) {
            for &x in column {
                file.write_all(&x.to_le_bytes())?;
            }
            *rows += widen(column.len());
        }
        Ok(())
    }

    /// Writes every column into `writer`, under the scope `<adjacency>.event` or
    /// `<adjacency>.pair`. Each must have `events` or `entries` rows.
    pub(super) fn write<Sc: Scratch<Writer = W>, K: ByteSink>(
        self,
        columns: &[Out],
        adjacency: &str,
        (entries, events): (u64, u64),
        scratch: &Sc,
        writer: &mut Writer<K>,
        memory: &Memory,
    ) -> Result<(), BuildError> {
        let mut buf = Decoded::default();
        for ((file, rows), column) in self.files.into_iter().zip(columns) {
            let (scope, expected) = if column.per_event() {
                (format!("{adjacency}.event"), events)
            } else {
                (format!("{adjacency}.pair"), entries)
            };
            debug_assert_eq!(rows, expected, "{}", column.name);
            let file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
            let source = scratch.seal(file)?;
            let spec = ColumnSpec::new(&column.name, column.ty, rows);
            let mut out = ColumnWriter::begin(writer, &scope, &spec, None)?;
            let mut reader = Chunked::new(&source, memory)?;
            let mut left = rows;
            while left > 0 {
                let mut batch = left.min(spec.batch_rows);
                left -= batch;
                out.begin_batch()?;
                while batch > 0 {
                    // `Chunked` hands out at most 4 KiB at a time.
                    let n = batch.min(512);
                    batch -= n;
                    let bytes = reader
                        .take(index(n * 8))?
                        .ok_or_else(|| io::Error::other("a column file ends early"))?;
                    push(&mut out, column.ty, bytes, &mut buf)?;
                }
                out.end_batch()?;
            }
            out.finish()?;
            drop(source);
        }
        Ok(())
    }
}

/// Hands `bytes`, little-endian `u64`, to `out` as values of `ty`.
fn push<K: ByteSink>(
    out: &mut ColumnWriter<'_, K>,
    ty: ColumnType,
    bytes: &[u8],
    buf: &mut Decoded,
) -> Result<(), BuildError> {
    let words = bytes
        .chunks_exact(8)
        .map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")));
    match ty {
        ColumnType::Float64 => {
            buf.f64s.clear();
            buf.f64s.extend(words.map(f64::from_bits));
            out.push(Values::F64(&buf.f64s))?;
        }
        ColumnType::UInt64 => {
            buf.u64s.clear();
            buf.u64s.extend(words);
            out.push(Values::U64(&buf.u64s))?;
        }
        _ => {
            buf.i64s.clear();
            buf.i64s
                .extend(words.map(|w| i64::from_le_bytes(w.to_le_bytes())));
            out.push(Values::I64(&buf.i64s))?;
        }
    }
    Ok(())
}

/// The buffer [`push`] decodes a piece of a column file into, one per type.
#[derive(Default)]
struct Decoded {
    f64s: Vec<f64>,
    u64s: Vec<u64>,
    i64s: Vec<i64>,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, MemorySource};
    use everygraph_format::adjacency::encode;
    use everygraph_format::columns::write_column;
    use everygraph_format::container::Kind;
    use everygraph_format::identity::compute;

    use super::*;

    /// The digest of a column holds what the plan counts for it, to the byte.
    #[test]
    fn the_digest_of_a_column_holds_what_the_plan_counts() {
        let graph = encode(&[0, 0], &[]).unwrap();
        let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
        let index = graph.index.as_bytes();
        for (name, kind, bytes) in [
            ("adjacency.out.index", Kind::ADJACENCY_INDEX, index),
            ("adjacency.out.data", Kind::ADJACENCY_DATA, &graph.data),
        ] {
            w.add_section(name, kind, bytes, None).unwrap();
        }
        // Batches of the fewest rows that fill the buffers of the values.
        let values = vec![1_u64; 1 << 16];
        let spec = ColumnSpec {
            batch_rows: DIGEST_ROWS,
            ..ColumnSpec::new("x", ColumnType::UInt64, widen(values.len()))
        };
        write_column(&mut w, "nodes", &spec, &values[..], None).unwrap();
        let layout = w.get(&SectionNames::new("nodes", "x").layout).unwrap().len;
        let budget = Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(Arc::clone(&budget));
        compute(w.sink(), w.entries(), (true, false), &memory).unwrap();
        assert_eq!(budget.peak(), digest_bytes(layout));
    }
}
