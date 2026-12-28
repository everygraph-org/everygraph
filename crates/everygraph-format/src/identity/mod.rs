// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The logical digests of a graph (`docs/spec/eg-container.md` § 6, "Graph identity"
//! and "Column digests"): the graph identity, over the node count, the directedness and
//! the lists of the out-adjacency with the multiplicity of each pair, and one digest per
//! property column, over its values. Neither depends on how the lists or the values are
//! encoded, so a re-encoding of the same graph keeps every stored result.
//!
//! The build computes both and writes them into its provenance record ([`seal`]);
//! readers take them from there ([`Container::graph_identity`](crate::container::Container::graph_identity),
//! [`Container::column_digest`](crate::container::Container::column_digest)), and
//! `verify --deep` computes them again and compares.
//!
//! The lists are hashed in **groups** of consecutive nodes. A group starts at node 0, at
//! every multiple of [`GROUP`], and at every node whose list starts in a later run of
//! [`GROUP`] entries than the list of the node before it. So a group holds at most
//! [`GROUP`] nodes and, but for one long list, about [`GROUP`] entries; the groups are
//! a function of the degrees alone, and are hashed in parallel.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::num::NonZeroUsize;

pub(crate) use everygraph_core::hex;
use everygraph_core::{
    ByteSink, ByteSource, InsufficientBudget, MAX_SEGMENT_BYTES, Memory, MemoryKind, ReadError,
    Reservation, Rounding, usize_of, widen,
};

use crate::adjacency::{AdjacencyEvents, FormatError, events_section_bytes};
use crate::adjacency::{
    AdjacencyIndex, Batch, IndexError, SLACK, index_bytes_bound, window_bytes_bound,
};
use crate::columns::{ColumnError, ColumnLayout, ColumnReader, MAX_LAYOUT_BYTES};
use crate::container::layout::small;
use crate::container::{
    ColumnDigest, ContainerError, Entry, GRAPH_ADJACENCY, GraphIdentity, IN_ADJACENCY, Kind,
    Provenance, RESULTS, Section, Writer,
};

mod counts;
mod hash;
mod scan;

pub(crate) use counts::{Counts, counts_section, is_summed};
pub(crate) use hash::ColumnHasher;
pub(crate) use scan::{Bytes, Pass, Scan, Stop, in_lists, scan, whole};

/// Nodes, and entries, per group of the lists (module docs).
pub const GROUP: u32 = 1 << 16;

const GRAPH_TAG: &[u8; 8] = b"EGGRAPH\0";
const COLUMN_TAG: &[u8; 8] = b"EGCOLUMN";

/// The most bytes [`compute`] reads into one buffer from a source that is not mapped:
/// one segment (ADR 0002), so any size the budget allows on 64-bit targets and 1 GiB on
/// wasm32. A build checks its index and `.events` section against it before any work.
pub const MAX_READ: u64 = MAX_SEGMENT_BYTES;

/// Bytes gathered before a call of the hash function: 16 of its 1 KiB chunks, which it
/// hashes side by side with SIMD.
pub(crate) const HASH_BUFFER: usize = 1 << 14;

/// Groups of the lists decoded by one task, one after another: the buffers held at once
/// are those of the tasks that run, so few tasks of several groups each keep a pass
/// over a small graph within a small budget, as the blocks of the encoding did.
const GROUPS_PER_TASK: NonZeroUsize = NonZeroUsize::new(8).expect("8 > 0");

/// The entries and the lists that a task decodes at a time, but for a longer list.
const DECODED: usize = 1 << 12;
const LISTS: u32 = 1 << 10;

/// The buffers of a task that can be a block of whole pages: the bytes of a group, and the
/// entries that it decodes at a time. What it holds of the lists themselves is below 32 KiB.
pub const TASK_ARRAYS: u64 = 2;

/// A summed graph keeps no event: its pairs are counted in the column `edges`.
pub(crate) const SUMMED_EVENTS: FormatError =
    FormatError::Invalid("an events section in a graph that sums its duplicates");

/// What the buffers of a pass over the lists are reserved as.
const PURPOSE: &str = "graph digest";

/// The digests [`compute`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Digests {
    /// The graph identity.
    pub graph: GraphIdentity,
    /// What the identity was computed from: BLAKE3 of the hashes of the out-adjacency's
    /// sections (`graph.sections`, spec § 6).
    pub graph_sections: [u8; 32],
    /// The digest of each property column that has one, and the hash of the column
    /// section it was computed from, by the name of that section
    /// (`<scope>/arrow/<column>`).
    pub columns: BTreeMap<String, (ColumnDigest, [u8; 32])>,
}

impl Digests {
    /// The parameters of the graph's provenance record that hold them (spec § 6):
    /// `graph` and `graph.sections`, and `digest.<column section>` for each column.
    pub fn parameters(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let columns = self
            .columns
            .iter()
            .map(|(name, (d, hash))| (ColumnDigest::parameter(name), format!("{d} {}", hex(hash))));
        [
            ("graph".to_owned(), self.graph.to_string()),
            ("graph.sections".to_owned(), hex(&self.graph_sections)),
        ]
        .into_iter()
        .chain(columns)
    }
}

/// What a graph identity was computed from (spec § 6): BLAKE3 of the 32-byte hashes of
/// `index`, `data` and, when the graph has one, `counts` ([`counts_section`]), in this
/// order. A reader takes the identity as the graph's only while this matches its sections.
pub(crate) fn sections_hash(index: &Entry, data: &Entry, counts: Option<&Entry>) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for e in [Some(index), Some(data), counts].into_iter().flatten() {
        hasher.update(&e.hash);
    }
    *hasher.finalize().as_bytes()
}

/// Why [`compute`] failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum DigestError {
    /// The source failed.
    Read(ReadError),
    /// The container failed: a record could not be written.
    Container(ContainerError),
    /// A section of the out-adjacency breaks its format.
    Adjacency(FormatError),
    /// A list of the out-adjacency is wrong: at this node, this.
    List(u32, &'static str),
    /// A section of the out-adjacency is missing.
    Missing(String),
    /// A column breaks its format.
    Column(ColumnError),
    /// A buffer does not fit the memory budget.
    Budget(InsufficientBudget),
    /// A buffer of this many bytes would pass the limit on a single allocation.
    TooLarge(u64),
}

impl fmt::Display for DigestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(e) => e.fmt(f),
            Self::Container(e) => e.fmt(f),
            Self::Adjacency(e) => e.fmt(f),
            Self::List(node, what) => write!(f, "node {node} of the graph: {what}"),
            Self::Missing(name) => write!(f, "the graph has no section {name}"),
            Self::Column(e) => e.fmt(f),
            Self::Budget(e) => e.fmt(f),
            Self::TooLarge(bytes) => write!(
                f,
                "a buffer of {bytes} bytes of the graph digest passes the allocation limit"
            ),
        }
    }
}

/// The message of the inner error is part of [`Display`](fmt::Display).
impl Error for DigestError {}

impl From<ReadError> for DigestError {
    fn from(e: ReadError) -> Self {
        Self::Read(e)
    }
}

impl From<ColumnError> for DigestError {
    fn from(e: ColumnError) -> Self {
        Self::Column(e)
    }
}

impl From<FormatError> for DigestError {
    fn from(e: FormatError) -> Self {
        Self::Adjacency(e)
    }
}

impl From<Stop> for DigestError {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Bad(node, what) | Stop::BadCounts(node, what) => Self::List(node, what),
            Stop::Budget(refused) => Self::Budget(refused),
            Stop::TooLarge(bytes) => Self::TooLarge(bytes),
            Stop::Read(e) => Self::Read(e),
        }
    }
}

impl From<ContainerError> for DigestError {
    fn from(e: ContainerError) -> Self {
        Self::Container(e)
    }
}

/// Computes the graph identity of the graph whose sections are `entries` of `source`, and
/// the digest of each of its property columns but those of the in-adjacency (derived from
/// the out-adjacency) and of results. The graph is `directed` or not; the multiplicity of
/// a pair is its value in the column `edges` when the graph is `summed` (its record says
/// `duplicates` = `sum`), and the number of its events when it is not. Buffers are
/// reserved against `memory`: for the lists, at most [`pass_bytes`]; then, one column at a
/// time, 4 times its layout and the buffers of one read of its values: at most 8,192 rows
/// and 256 KiB of values (8 rows, up to 8 MiB, for values wider than 32 KiB) and their
/// validity bits, however long the column and its strings.
///
/// # Errors
///
/// [`DigestError`]: the out-adjacency is missing, a section breaks its format, the
/// source failed, or a buffer did not fit.
pub fn compute<'a, S: ByteSource + Sync>(
    source: &'a S,
    entries: impl IntoIterator<Item = &'a Entry>,
    (directed, summed): (bool, bool),
    memory: &Memory,
) -> Result<Digests, DigestError> {
    let entries: BTreeMap<&str, &Entry> = entries.into_iter().map(|e| (&*e.name, e)).collect();
    let section = |suffix: &str| entries.get(&*format!("{GRAPH_ADJACENCY}{suffix}")).copied();
    let missing = |suffix: &str| DigestError::Missing(format!("{GRAPH_ADJACENCY}{suffix}"));
    let index_entry = section(".index").ok_or_else(|| missing(".index"))?;
    let data_entry = section(".data").ok_or_else(|| missing(".data"))?;
    // The reservation of the events is released after what it covers is freed: at the end of
    // the block, in reverse order.
    let graph = {
        let mut held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
        let index = AdjacencyIndex::open(source, index_entry, memory).map_err(|e| match e {
            IndexError::Read(e) => e.into(),
            IndexError::Format(e) => e.into(),
            IndexError::Damaged => ContainerError::Damaged {
                name: index_entry.name.to_string(),
            }
            .into(),
            IndexError::Memory(e) => DigestError::from(Stop::from(e)),
        })?;
        // Before the multiplicities are read by the entries that the index gives: a data
        // part of its length has a byte or more for each.
        let data = Bytes::of(source, data_entry);
        if data.len != index.data_bytes() {
            return Err(DigestError::Adjacency(FormatError::Length {
                expected: index.data_bytes(),
                actual: data.len,
            }));
        }
        if index.has_events() && summed {
            return Err(DigestError::Adjacency(SUMMED_EVENTS));
        }
        let events_entry = match (index.has_events(), section(".events")) {
            (false, _) => None,
            (true, None) => return Err(missing(".events")),
            (true, Some(entry)) => Some(entry),
        };
        let events_bytes = match events_entry {
            Some(entry) => {
                held.try_grow(entry.len.saturating_mul(3))
                    .map_err(DigestError::Budget)?;
                Some(read_whole(source, entry)?)
            }
            None => None,
        };
        let events = events_bytes
            .as_deref()
            .map(|b| AdjacencyEvents::parse(b, &index))
            .transpose()?;
        let counts = match &events {
            Some(events) => {
                events.check()?;
                Counts::Events(events)
            }
            None if summed => {
                let get = |name: &str| entries.get(name).copied();
                Counts::summed(source, get, GRAPH_ADJACENCY, index.entries())?
            }
            None => Counts::One,
        };
        let pass = Pass {
            digest: true,
            sums: false,
        };
        let (found, leaves_held) = scan(&index, &data, &counts, memory, pass)?;
        let nodes = u64::from(index.nodes());
        let graph = graph_identity(nodes, directed, index.entries(), found.rows, &found.leaves);
        drop((found, leaves_held));
        graph
    };
    let mut columns = BTreeMap::new();
    for (name, entry) in &entries {
        let Some(layout_name) = digested_column(entry) else {
            continue;
        };
        let layout_entry = entries
            .get(&*layout_name)
            .ok_or_else(|| DigestError::Missing(layout_name.clone()))?;
        if layout_entry.len > MAX_LAYOUT_BYTES {
            return Err(ColumnError::Invalid("a layout section exceeds 16 MiB").into());
        }
        let mut held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
        held.try_grow(ColumnLayout::read_bytes(layout_entry.len))
            .map_err(DigestError::Budget)?;
        let bytes = read_whole(source, layout_entry)?;
        let layout = ColumnLayout::parse(&bytes)?;
        let column = ColumnReader::open(&layout, Section::of(source, entry))?;
        held.try_grow(column.check_bytes())
            .map_err(DigestError::Budget)?;
        let (_, digest) = column.check_values()?;
        columns.insert((*name).to_owned(), (digest, entry.hash));
    }
    Ok(Digests {
        graph,
        graph_sections: sections_hash(
            index_entry,
            data_entry,
            entries
                .get(&*counts_section(GRAPH_ADJACENCY, summed))
                .copied(),
        ),
        columns,
    })
}

/// The bytes of section `entry` of `source`: borrowed when it is in memory or mapped, read into
/// a buffer of at most [`MAX_READ`] bytes otherwise.
fn read_whole<'f, S: ByteSource>(
    source: &'f S,
    entry: &Entry,
) -> Result<Cow<'f, [u8]>, DigestError> {
    if let Some(bytes) = source.slice(entry.offset..entry.offset.saturating_add(entry.len)) {
        return Ok(Cow::Borrowed(bytes));
    }
    if entry.len > MAX_READ {
        return Err(DigestError::TooLarge(entry.len));
    }
    let mut buf = vec![0; small(entry.len)];
    source.read_at(entry.offset, &mut buf)?;
    Ok(Cow::Owned(buf))
}

/// The most memory [`compute`] reserves for the lists of a graph of `nodes` nodes and
/// `entries` entries, whose lists take `data_bytes`, with `events` stored events when it
/// has a `.events` section, on as many threads as `longest` has lengths: the index, the
/// `.events` section and its parse, the group starts and leaves, and for each task that
/// runs the bytes of a group and the lists that it decodes at a time. `longest` bounds the
/// longest lists, one per thread, in any order; a list is also at most `nodes` long. A
/// task's buffers hold whole pages as `rounding` says: a plan made before the pages are known
/// adds a page for each of [`TASK_ARRAYS`]. A build checks it before any work, with its other
/// steps. The column digests come after the lists and are not counted here ([`compute`]).
#[must_use]
pub fn pass_bytes(
    nodes: u64,
    entries: u64,
    data_bytes: u64,
    events: Option<u64>,
    longest: &[u64],
    rounding: Rounding,
) -> u64 {
    let index = index_bytes_bound(nodes, entries);
    let events = events.map_or(0, |e| {
        events_section_bytes(entries, e).map_or(u64::MAX, |b| b.saturating_mul(3))
    });
    let groups = nodes / u64::from(GROUP) + entries / u64::from(GROUP) + 2;
    // A task's buffers grow to its largest group and its longest list. A group's lists are
    // at most a run of GROUP entries and one long list, and no more than the data. The
    // tasks that run at once hold different lists, so the longest lists bound them.
    let per_task = |list: u64| {
        let list = list.min(nodes);
        let group = (u64::from(GROUP) + list).min(entries);
        let decoded = list.max(widen(DECODED)).min(entries) + widen(SLACK);
        let lists = usize_of(u32::try_from(nodes).unwrap_or(LISTS).min(LISTS));
        rounding
            .block(window_bytes_bound(group).min(data_bytes))
            .saturating_add(Batch::held_for(decoded, lists, rounding))
    };
    let mut longest = longest.to_vec();
    longest.sort_unstable_by(|a, b| b.cmp(a));
    let tasks =
        usize::try_from(groups.div_ceil(GROUPS_PER_TASK.get() as u64)).unwrap_or(usize::MAX);
    let lists = longest
        .into_iter()
        .take(tasks)
        .fold(0, |sum: u64, list| sum.saturating_add(per_task(list)));
    index
        .saturating_add(events)
        .saturating_add(groups * 36)
        .saturating_add(lists)
}

/// Records what a build records (spec § 6): adds `record`, with the graph identity and
/// the column digests of the graph `writer` holds among its parameters, as the
/// provenance record `name`, and makes it the record of every section that has none.
/// The graph is directed or not as `directed` says; when the record's `duplicates` is
/// `sum`, the multiplicities are the column `edges`. Nothing is added when a digest cannot
/// be computed.
///
/// # Errors
///
/// As [`compute`], and [`DigestError::Container`] when the record cannot be added.
pub fn seal<S: ByteSink + Sync>(
    writer: &mut Writer<S>,
    name: &str,
    mut record: Provenance,
    directed: bool,
    memory: &Memory,
) -> Result<(), DigestError> {
    let graph = (directed, is_summed(&record.parameters));
    let digests = compute(writer.sink(), writer.entries(), graph, memory)?;
    record.parameters.extend(digests.parameters());
    let bare: Vec<String> = writer
        .entries()
        .filter(|e| e.provenance.is_none() && e.kind != Kind::PROVENANCE)
        .map(|e| e.name.to_string())
        .collect();
    writer.add_provenance(name, &record)?;
    for section in bare {
        writer.set_provenance(&section, Some(name))?;
    }
    Ok(())
}

/// The name of the layout section of `entry` when it is a column with a digest of its
/// own: a column section (kind 7) that holds neither a column of the in-adjacency nor
/// one of a result.
pub(crate) fn digested_column(entry: &Entry) -> Option<String> {
    let name = &*entry.name;
    if entry.kind != Kind::COLUMN || name.starts_with(IN_ADJACENCY) || name.starts_with(RESULTS) {
        return None;
    }
    let (scope, column) = name.split_once("/arrow/")?;
    Some(format!("{scope}/layout/{column}"))
}

/// The graph identity of a graph of `nodes` nodes, directed or not, with `pairs` entries
/// in its out-adjacency and `rows` rows, the sum of their multiplicities, whose groups
/// hash to `leaves`, in order.
pub(crate) fn graph_identity(
    nodes: u64,
    directed: bool,
    pairs: u64,
    rows: u64,
    leaves: &[[u8; 32]],
) -> GraphIdentity {
    let mut hasher = blake3::Hasher::new();
    hasher.update(GRAPH_TAG);
    hasher.update(&nodes.to_le_bytes());
    hasher.update(&[u8::from(directed)]);
    hasher.update(&pairs.to_le_bytes());
    hasher.update(&rows.to_le_bytes());
    for leaf in leaves {
        hasher.update(leaf);
    }
    GraphIdentity::from_bytes(*hasher.finalize().as_bytes())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, MemorySource};

    use super::scan::group_starts;
    use super::*;
    use crate::adjacency::{Encoded, encode};

    /// A writer holding the adjacency of `n` nodes of up to two neighbours each, and its
    /// encoding.
    fn graph(n: u32) -> (Writer<MemorySource<Vec<u8>>>, Encoded) {
        let mut offsets = vec![0_u64];
        let mut targets = Vec::new();
        for v in 0..n {
            let mut list: Vec<u32> = [(v * 7 + 1) % n, (v * 13 + 5) % n]
                .into_iter()
                .filter(|&t| t != v)
                .collect();
            list.sort_unstable();
            list.dedup();
            targets.extend(list);
            offsets.push(targets.len() as u64);
        }
        let e = encode(&offsets, &targets).unwrap();
        let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
        let index = e.index.as_bytes();
        w.add_section("adjacency.out.index", Kind::ADJACENCY_INDEX, index, None)
            .unwrap();
        w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
            .unwrap();
        (w, e)
    }

    /// A scan reserves its group starts and leaves before it makes them: 4 and 32 bytes
    /// a group, for groups of nodes and of entries alike, on graphs of one, two and many
    /// groups.
    #[test]
    fn a_scan_reserves_its_group_starts_and_leaves() {
        let isolated = |n: usize| {
            let e = encode(&vec![0; n + 1], &[]).unwrap();
            let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
            w.add_section("adjacency.out.data", Kind::ADJACENCY_DATA, &e.data, None)
                .unwrap();
            (w, e)
        };
        let pass = Pass {
            digest: true,
            sums: false,
        };
        for (w, e) in [
            isolated(5),
            isolated(GROUP as usize + 5),
            graph((1 << 18) + 5),
        ] {
            let entries: Vec<Entry> = w.entries().cloned().collect();
            let index = &e.index;
            let data = Bytes::of(w.sink(), &entries[0]);
            let Ok((found, held)) = scan(index, &data, &Counts::One, &Memory::unlimited(), pass)
            else {
                panic!("the scan failed");
            };
            let starts = group_starts(index).len() as u64;
            let need = 4 * starts + 32 * found.leaves.len() as u64;
            assert!(held.bytes() >= need, "{} B held for {need} B", held.bytes());
        }
    }

    /// The leaves of a graph's identity are held in one block of their count, the bytes
    /// their reservation counts: a vector grown leaf by leaf would hold up to twice that.
    #[test]
    fn the_leaves_are_held_in_one_block_of_their_count() {
        // 2^18 + 5 nodes and about twice as many entries: groups for two tasks.
        let (w, e) = graph((1 << 18) + 5);
        let entries: Vec<Entry> = w.entries().cloned().collect();
        let index = &e.index;
        let data = Bytes::of(w.sink(), &entries[0]);
        let pass = Pass {
            digest: true,
            sums: false,
        };
        let Ok((found, _held)) = scan(index, &data, &Counts::One, &Memory::unlimited(), pass)
        else {
            panic!("the scan failed");
        };
        assert_eq!(found.leaves.len(), group_starts(index).len() - 1);
        assert!(found.leaves.len() > GROUPS_PER_TASK.get());
        assert_eq!(found.leaves.capacity(), found.leaves.len());
    }

    /// A column's digest is that of its bytes in order however they are split: a piece
    /// that fills the buffer, one that does not fit beside what it holds, one that is
    /// larger than it, and single bytes before and after each.
    #[test]
    fn a_column_digest_does_not_depend_on_how_its_bytes_are_split() {
        let bytes: Vec<u8> = (0..4 * HASH_BUFFER + 7)
            .map(|i| u8::try_from(i * 31 % 251).unwrap())
            .collect();
        let digest = |pieces: &[usize]| {
            let mut hasher = ColumnHasher::new(3, 8, 0, 9);
            let mut at = 0;
            for &len in pieces.iter().chain([&usize::MAX]) {
                let end = at + len.min(bytes.len() - at);
                hasher.values(&bytes[at..end]);
                at = end;
            }
            hasher.finish()
        };
        let h = HASH_BUFFER;
        let whole = digest(&[]);
        for pieces in [
            &[1, h, h - 1, 1, 1][..],
            &[h - 1, 1, 1, h + 3, 2],
            &[1; 3],
            &[5, h - 5, h, 7, h - 7],
        ] {
            assert_eq!(digest(pieces), whole, "{pieces:?}");
        }
    }

    /// On 64-bit targets a section of an unmapped source above 1 GiB (a large `.events`
    /// section) is read into one buffer: the build's file sink is not mapped. One above the
    /// limit is refused before its buffer is made.
    #[test]
    #[cfg(target_pointer_width = "64")]
    #[cfg_attr(miri, ignore = "a buffer of 1 GiB")]
    fn a_section_above_one_gib_of_an_unmapped_source_is_read() {
        /// A source of zeros that is never mapped.
        struct Zeros(u64);

        impl ByteSource for Zeros {
            fn len(&self) -> u64 {
                self.0
            }

            fn read_at(&self, _: u64, buf: &mut [u8]) -> Result<(), ReadError> {
                buf.fill(0);
                Ok(())
            }
        }

        let events = |len| Entry {
            name: "adjacency.out.events".into(),
            kind: Kind::ADJACENCY_EVENTS,
            codec: crate::container::Codec::NONE,
            offset: 0,
            len,
            hash: [0; 32],
            provenance: None,
        };
        let len = (1 << 30) + 1;
        assert_eq!(
            read_whole(&Zeros(len), &events(len)).unwrap().len() as u64,
            len
        );
        let refused = read_whole(&Zeros(MAX_READ + 1), &events(MAX_READ + 1));
        assert!(matches!(refused, Err(DigestError::TooLarge(b)) if b == MAX_READ + 1));
    }

    /// The longest record there is, 5 GiB, is more than a 32-bit target addresses, and no test
    /// holds it. A short list of its line is read with it, from a place of its own. The two are
    /// refused before a byte of them is read: by the budget, or as more than the target allocates.
    #[test]
    fn a_record_past_4_gib_is_refused() {
        /// A file whose data part nothing reads.
        struct Unread {
            index: Vec<u8>,
            data: u64,
        }

        impl ByteSource for Unread {
            fn len(&self) -> u64 {
                4096 + self.data
            }

            fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<(), ReadError> {
                assert!(at < 4096, "the data is not to be read");
                buf.copy_from_slice(&self.index[small(at)..][..buf.len()]);
                Ok(())
            }
        }

        // Three nodes (`docs/spec/eg-adjacency.md` § 3): a list of one entry in one byte, the
        // longest list, and one of 16 entries, whose record of 20 bytes lies between the two.
        let (longest, record) = (u64::from(u32::MAX), (5_u64 << 30) - 1);
        let (place, entries) = (record + 20, 1 + longest + 16);
        let data = place + 1;
        let codes = u64::from_le_bytes([4, 0x80, 0x80, 0, 0, 0, 0, 0]);
        let index: Vec<u8> = [
            // The header, the line of the nodes, the last line, the items of the long lists.
            [u64::from_le_bytes(*b"EGADJIDX"), 2, 3, entries],
            [data, 8, 0, 0],
            [place, 1 << 47, codes, 0],
            [0; 4],
            [data | 8 << 48, entries, 0, 0],
            [0; 4],
            [longest, place, longest + 16, 20],
        ]
        .as_flattened()
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
        let parsed = AdjacencyIndex::parse(&index).unwrap();
        assert_eq!(parsed.data_ranges(0..2), [0..record, place..data]);
        let entry = |name: &str, kind, offset, len, hash| Entry {
            name: name.into(),
            kind,
            codec: crate::container::Codec::NONE,
            offset,
            len,
            hash,
            provenance: None,
        };
        let (len, hash) = (index.len() as u64, *blake3::hash(&index).as_bytes());
        let sections = [
            entry("adjacency.out.index", Kind::ADJACENCY_INDEX, 0, len, hash),
            entry(
                "adjacency.out.data",
                Kind::ADJACENCY_DATA,
                4096,
                data,
                [0; 32],
            ),
        ];
        let memory = Memory::from(Arc::new(Budget::new(1 << 30)));
        let file = Unread { index, data };
        let refused = compute(&file, &sections, (true, false), &memory).unwrap_err();
        let bytes = match &refused {
            DigestError::Budget(e) if cfg!(target_pointer_width = "64") => e.needed,
            DigestError::TooLarge(bytes) if cfg!(target_pointer_width = "32") => *bytes,
            _ => 0,
        };
        assert_eq!(bytes, 5 << 30, "{refused}");
    }
}
