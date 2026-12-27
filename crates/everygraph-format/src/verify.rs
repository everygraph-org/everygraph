// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Checking a graph file: what `everygraph verify` runs.
//!
//! [`verify`] checks a `.eg` container against `docs/spec/eg-container.md` and every
//! adjacency in it against `docs/spec/eg-adjacency.md` § 5. It does not stop at the
//! first problem: the [`Report`] lists each one with the section it is in.
//!
//! - [`Depth::Fast`] reads the header blocks (bytes 128 to 4095 zero; the other block
//!   valid or empty, else a note), the table of contents, the file's length and the
//!   table's padding, the names and kinds of the adjacency sections, and the hash and
//!   padding of every section of at most [`FAST_SECTION_BYTES`].
//! - [`Depth::Deep`] reads everything: the hash and padding of every section, and the
//!   structure of every adjacency — its index, every record, lists strictly increasing
//!   with every neighbour below the node count; no self-loops and symmetric lists when
//!   its provenance declares `self_loops` = `drop` and `directed` = `false` (spec § 6);
//!   the `.events` section whole when the index announces one, or the column `edges` that
//!   counts the rows of each pair of a graph built with `duplicates` = `sum`; the
//!   `.stats` section, when there is one, whose every count is counted again from the
//!   lists (adjacency spec § 3.3); and an in-adjacency (`<base>.in`) that is the
//!   transpose of its out-adjacency, multiplicities included, with a `.events` section
//!   exactly when the out-adjacency has one (adjacency spec § 5);
//!   the graph identity its provenance gives, computed again from its lists (spec § 6);
//!   and every property column (`docs/spec/eg-columns.md` § 7): its layout and
//!   statistics under the names of § 6, its framing, every value, statistics that are
//!   those of its values, its digest against the one its record gives, the rows its
//!   adjacency gives a scope `<adj>.pair` or `<adj>.event`, and what the build derives
//!   from the events.
//!
//! Sections are hashed in parallel (`everygraph_core::par`), each in pieces of at most
//! 1 MiB unless the source is in memory or mapped. Lists are decoded in parallel by the
//! groups of the graph identity ([`identity`](crate::identity)), a piece of a group at a
//! time; from a source that is not mapped, the bytes of each piece, of a section or of a
//! group, are read into a buffer reserved against the caller's [`Memory`], so the memory
//! used is that of the largest pieces, not of the file; but the size of the in-lists of a
//! `.stats` record is counted again on one thread, with 9 bytes a node (adjacency spec § 5).
//! Symmetry and transposition are compared through a sum of pair hashes, each times the
//! pair's multiplicity, in constant memory per group. Each provenance record is decoded
//! once.
//!
//! The identifier dictionary (`ids.*`) is checked by `everygraph_ingest::ids`, which this
//! crate does not depend on.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_core::le::u64_at;
use everygraph_core::{ByteSource, Memory, MemoryKind, ReadError, Reservation, par, widen};

use crate::adjacency::lines::{
    AdjacencyIndex, AdjacencyStats, DegreeProfile, IndexError, MAX_SECTION_BYTES, STATS_HEAP_BYTES,
};
use crate::adjacency::{AdjacencyEvents, FormatError};
use crate::columns::ColumnError;
use crate::container::layout::{self, BLOCK_USIZE, Block, HEADER_USED, padded, small};
use crate::container::read::{HASH_CHUNK, hash_range};
use crate::container::{Container, ContainerError, Entry, GRAPH_ADJACENCY, Kind, MAX_TOC_BYTES};
use crate::identity::{
    Bytes, Counts, Pass, SUMMED_EVENTS, Scan, Stop, counts_section, graph_identity, hex, in_lists,
    is_summed, scan, sections_hash, whole,
};

/// The largest section whose hash [`Depth::Fast`] checks.
pub const FAST_SECTION_BYTES: u64 = 1 << 20;

/// What the buffers of the structural check are reserved as.
const PURPOSE: &str = "verify";

/// What the buffers that read the sections to hash them are reserved as.
const HASHES: &str = "section hashes";

/// The least bytes of a section read at a time to hash it, where the memory holds no more.
const LEAST_PIECE: usize = 1 << 12;

/// How much of the file [`verify`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// The header, the table of contents and the small sections.
    Fast,
    /// Every byte and every invariant.
    Deep,
}

/// One thing that is wrong with the file, or worth a note.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Problem {
    /// The section it is in; `None` for the header blocks, the table of contents and
    /// the file as a whole.
    pub section: Option<String>,
    /// What is wrong: one sentence, without a full stop.
    pub what: String,
}

/// The nodes and entries of one adjacency that was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AdjacencyFacts {
    /// Its name: `adjacency.out` for the sections `adjacency.out.index` and `.data`.
    pub name: String,
    /// Its number of nodes.
    pub nodes: u32,
    /// Its number of entries (pairs).
    pub entries: u64,
    /// Its stored events, when it has a `.events` section.
    pub events: Option<u64>,
    /// The most stored events of one entry: 1 without a `.events` section, 0 without
    /// an entry.
    pub multiplicity_max: u64,
}

/// What [`verify`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    /// The generation the file reads as; `None` when it could not be opened.
    pub generation: Option<u64>,
    /// A newer commit that the file holds but that cannot be read, so that the file
    /// reads as [`generation`](Self::generation): its table of contents is damaged, or
    /// its header block is damaged or was cut short while it was written. No reader can
    /// tell these from a commit that never finished, so it is not a problem
    /// (`design/DECISIONS.md`, "A lost newest commit").
    pub lost_generation: Option<u64>,
    /// Sections in the table of contents.
    pub sections: usize,
    /// Sections whose hash was checked.
    pub sections_hashed: usize,
    /// Bytes hashed, padding not included.
    pub bytes_hashed: u64,
    /// The adjacencies whose structure was checked and found sound.
    pub adjacencies: Vec<AdjacencyFacts>,
    /// Everything that is wrong, header first, then in the order of the file.
    pub problems: Vec<Problem>,
    /// What may be damage or the trace of a commit that was cut short, which no reader
    /// can tell apart, and which leaves what the file holds whole.
    pub notes: Vec<Problem>,
    /// Checks that could not be made, each one sentence without a full stop.
    pub unchecked: Vec<String>,
}

impl Report {
    /// Whether no problem was found.
    #[must_use]
    pub fn is_intact(&self) -> bool {
        self.problems.is_empty()
    }

    /// Whether a problem names `section`.
    fn names(&self, section: &str) -> bool {
        let name = Some(section);
        self.problems.iter().any(|p| p.section.as_deref() == name)
    }

    /// Adds a problem: how callers add what they check beyond this crate (the
    /// identifier dictionary).
    pub fn problem(&mut self, section: Option<&str>, what: impl Into<String>) {
        self.problems.push(Problem {
            section: section.map(str::to_owned),
            what: what.into(),
        });
    }
}

/// Checks the graph file held by `source`. Buffers of the structural check are reserved
/// against `memory`; what does not fit is reported as unchecked.
///
/// A file that cannot be opened as a container is a problem of the report, not an
/// error: "not a graph file" is something `verify` finds.
///
/// # Errors
///
/// [`ReadError::Backend`] when the source fails to deliver bytes (an I/O error): the
/// file could not be checked, which is not the same as damage.
pub fn verify<S: ByteSource + Sync>(
    source: &S,
    depth: Depth,
    memory: &Memory,
) -> Result<Report, ReadError> {
    let mut report = Report::default();
    let file = match Container::open(source) {
        Ok(file) => file,
        Err(ContainerError::Read(e @ ReadError::Backend(_))) => return Err(e),
        Err(e) => {
            report.problem(None, e.to_string());
            return Ok(report);
        }
    };
    report.generation = Some(file.generation());
    report.sections = file.entries().len();
    check_commit(&file, &mut report)?;
    check_sections(&file, depth, memory, &mut report)?;
    check_names(&file, &mut report);
    if depth == Depth::Deep {
        check_adjacencies(&file, memory, &mut report)?;
        let adjacencies = std::mem::take(&mut report.adjacencies);
        crate::columns::verify_columns(&file, &adjacencies, memory, &mut report)?;
        crate::container::verify_results(&file, &adjacencies, &mut report)?;
        check_records(&file, &mut report)?;
        report.adjacencies = adjacencies;
    }
    Ok(report)
}

/// Every provenance record decodes (spec § 6): a record whose hash holds but whose bytes
/// break the layout is a problem, whatever refers to it.
fn check_records<S: ByteSource>(file: &Container<S>, report: &mut Report) -> Result<(), ReadError> {
    for e in file.entries().iter().filter(|e| e.kind == Kind::PROVENANCE) {
        match file.read_provenance(&e.name) {
            Ok(_) => {}
            Err(ContainerError::Read(r @ ReadError::Backend(_))) => return Err(r),
            Err(ContainerError::Damaged { .. }) => {}
            Err(why) => report.problem(Some(&e.name), why.to_string()),
        }
    }
    Ok(())
}

/// The header blocks, the fallback state, the file's length and the table's padding.
fn check_commit<S: ByteSource>(file: &Container<S>, report: &mut Report) -> Result<(), ReadError> {
    let source = file.source();
    report.lost_generation = file.recovered_from();
    for index in 0..2u32 {
        if file.unreadable_block() == Some(index) {
            report.problem(None, format!("header block {index} cannot be read"));
            continue;
        }
        let start = u64::from(index) * BLOCK_USIZE as u64;
        let end = (start + BLOCK_USIZE as u64).min(source.len());
        let mut block = vec![0u8; small(end.saturating_sub(start))];
        source.read_at(start, &mut block)?;
        let (head, rest) = block.split_at(HEADER_USED.min(block.len()));
        // No commit writes there (spec § 2).
        if rest.iter().any(|&b| b != 0) {
            report.problem(
                None,
                format!("header block {index}: bytes 128 to 4095 are not zero"),
            );
        }
        match layout::decode_header(head, index) {
            Block::Valid(_) => {}
            Block::Absent if head.iter().all(|&b| b == 0) => {}
            // Not the block the file reads from (that one is valid): a commit cut short
            // leaves any bytes here, and the next commit writes the block whole (§ 8).
            _ => {
                report.notes.push(Problem {
                    section: None,
                    what: format!(
                        "header block {index} holds no valid header: a commit was cut short, \
                         or the block is damaged; the file reads as generation {}",
                        file.generation()
                    ),
                });
                if points_to_newer_table(file, head)? {
                    report.lost_generation = file.generation().checked_add(1);
                }
            }
        }
    }
    let header = file.header();
    let toc_end = header.toc_offset + header.toc_len;
    let committed = file.committed_len();
    if source.len() < committed {
        report.problem(
            None,
            format!(
                "the file ends at byte {}, before the end of its last commit ({committed})",
                source.len()
            ),
        );
    } else if !is_zero(source, toc_end, committed)? {
        report.problem(None, "the padding after the table of contents is not zero");
    }
    Ok(())
}

/// Whether the table of contents that an invalid header block `head` points to is that of
/// the commit after the one `file` reads as: it lies past that commit's end, where only a
/// later commit writes (spec § 8), and matches its hash. Its sections and its table are
/// whole, so its block alone lost it. The block's other fields may be the damaged ones:
/// its magic is not asked for, nor its generation, which is the next one by the protocol.
fn points_to_newer_table<S: ByteSource>(
    file: &Container<S>,
    head: &[u8],
) -> Result<bool, ReadError> {
    let source = file.source();
    if head.len() < HEADER_USED {
        return Ok(false);
    }
    let (offset, len) = (u64_at(head, 48), u64_at(head, 56));
    let fits = offset
        .checked_add(len)
        .is_some_and(|end| end <= source.len());
    if offset < file.committed_len() || len > MAX_TOC_BYTES || !fits {
        return Ok(false);
    }
    let mut toc = vec![0u8; small(len)];
    source.read_at(offset, &mut toc)?;
    Ok(blake3::hash(&toc).as_bytes()[..] == head[64..96])
}

/// Whether bytes `start..end` of `source` are zero (a range of at most one block).
fn is_zero<S: ByteSource>(source: &S, start: u64, end: u64) -> Result<bool, ReadError> {
    let mut bytes = vec![0u8; small(end - start)];
    source.read_at(start, &mut bytes)?;
    Ok(bytes.iter().all(|&b| b == 0))
}

/// The hash and padding of each section, in parallel.
fn check_sections<S: ByteSource + Sync>(
    file: &Container<S>,
    depth: Depth,
    memory: &Memory,
    report: &mut Report,
) -> Result<(), ReadError> {
    let mut chosen: Vec<&Entry> = file
        .entries()
        .iter()
        .filter(|e| depth == Depth::Deep || e.len <= FAST_SECTION_BYTES)
        .collect();
    chosen.sort_by_key(|e| e.offset);
    let mut held = Reservation::empty(memory, HASHES, MemoryKind::Anonymous);
    let Some((one_by_one, piece)) = hash_pieces(file.source(), &chosen, &mut held) else {
        report
            .unchecked
            .push("the hashes of the sections (not enough memory for their buffers)".to_owned());
        return Ok(());
    };
    let grain = if one_by_one { chosen.len() } else { 1 };
    let grain = NonZeroUsize::new(grain).unwrap_or(NonZeroUsize::MIN);
    let found = par::map_ranges(chosen.len(), grain, |range| {
        range
            .map(|i| check_section(file, chosen[i], piece))
            .collect::<Vec<_>>()
    });
    for (entry, outcome) in chosen.iter().zip(found.into_iter().flatten()) {
        if let Some(what) = outcome? {
            report.problem(Some(&entry.name), what);
        }
        report.sections_hashed += 1;
        report.bytes_hashed += entry.len;
    }
    Ok(())
}

/// The bytes of `sections` read at a time to hash them, and whether they are hashed one
/// after another: a buffer on every thread, the largest that `held` can grow by, or one
/// buffer of the least size; `None` when `held` cannot grow by that. A source in memory
/// or mapped needs none.
fn hash_pieces<S: ByteSource>(
    source: &S,
    sections: &[&Entry],
    held: &mut Reservation,
) -> Option<(bool, usize)> {
    let copied = |e: &&&Entry| source.slice(e.offset..e.offset + e.len).is_none();
    let Some(longest) = sections.iter().filter(copied).map(|e| e.len).max() else {
        return Some((false, HASH_CHUNK));
    };
    let threads = par::sum_over_threads(|| Some(1)).unwrap_or(1);
    let whole = small(longest.min(HASH_CHUNK as u64));
    std::iter::successors(Some(whole), |&piece| {
        (piece > LEAST_PIECE).then(|| (piece / 2).max(LEAST_PIECE))
    })
    .map(|piece| (false, piece))
    .chain([(true, whole.min(LEAST_PIECE))])
    .find(|&(one_by_one, piece)| {
        let buffers = if one_by_one { 1 } else { threads };
        held.try_grow(buffers * piece as u64).is_ok()
    })
}

/// What is wrong with one section's bytes, if anything, read `piece` bytes at a time.
/// Opening has checked that every section and its padding end before the table of
/// contents, inside the file.
fn check_section<S: ByteSource>(
    file: &Container<S>,
    entry: &Entry,
    piece: usize,
) -> Result<Option<&'static str>, ReadError> {
    let source = file.source();
    let hash = hash_range(source, entry.offset, entry.len, piece)?;
    if hash != entry.hash {
        return Ok(Some("its bytes do not match its hash"));
    }
    let end = entry.offset + entry.len;
    if !is_zero(source, end, padded(entry.offset, entry.len))? {
        return Ok(Some("its padding is not zero"));
    }
    Ok(None)
}

/// The names the adjacency format gives its sections, against their kinds (adjacency
/// spec § 3.1, § 5): `<adj>.index` (kind 2) and `<adj>.data` (kind 3) in pairs, and
/// `<adj>.events` (kind 5, and only that kind) beside an index; the same for the
/// adjacencies of results, kinds 11 to 13; and `<adj>.stats` (kind 14) beside the index
/// of a graph's adjacency.
fn check_names<S: ByteSource>(file: &Container<S>, report: &mut Report) {
    let has = |name: &str, kind: Kind| file.get(name).is_some_and(|e| e.kind == kind);
    for e in file.entries() {
        let name = &*e.name;
        let (suffix, partner) = match e.kind {
            Kind::ADJACENCY_INDEX => (".index", (".data", Kind::ADJACENCY_DATA)),
            Kind::ADJACENCY_DATA => (".data", (".index", Kind::ADJACENCY_INDEX)),
            Kind::ADJACENCY_EVENTS => (".events", (".index", Kind::ADJACENCY_INDEX)),
            Kind::RESULT_ADJACENCY_INDEX => (".index", (".data", Kind::RESULT_ADJACENCY_DATA)),
            Kind::RESULT_ADJACENCY_DATA => (".data", (".index", Kind::RESULT_ADJACENCY_INDEX)),
            Kind::RESULT_ADJACENCY_EVENTS => (".events", (".index", Kind::RESULT_ADJACENCY_INDEX)),
            Kind::ADJACENCY_STATS => (".stats", (".index", Kind::ADJACENCY_INDEX)),
            _ if name.ends_with(".events") => {
                report.problem(
                    Some(name),
                    "it is named like an events section but is not one",
                );
                continue;
            }
            _ if name.ends_with(".stats") => {
                report.problem(
                    Some(name),
                    "it is named like a statistics section but is not one",
                );
                continue;
            }
            _ => continue,
        };
        match name.strip_suffix(suffix) {
            None => report.problem(
                Some(name),
                format!("an adjacency section whose name does not end in {suffix}"),
            ),
            Some(base) if !has(&format!("{base}{}", partner.0), partner.1) => report.problem(
                Some(name),
                format!("the adjacency has no {base}{} section", partner.0),
            ),
            Some(_) => {}
        }
    }
}

/// One adjacency whose lists were decoded and found sound.
struct Checked {
    facts: AdjacencyFacts,
    scan: Scan,
}

/// The parameters of each provenance record, decoded at most once (spec § 7, "No
/// amplification").
type Declared = BTreeMap<Arc<str>, Option<BTreeMap<String, String>>>;

/// The structure of every adjacency, and the in-adjacencies against their out-adjacency.
/// The adjacencies of results are checked for structure and symmetry, and left out of
/// the report's list of the graph's adjacencies.
fn check_adjacencies<S: ByteSource + Sync>(
    file: &Container<S>,
    memory: &Memory,
    report: &mut Report,
) -> Result<(), ReadError> {
    let mut declared = Declared::new();
    let mut checked = BTreeMap::new();
    for e in file.entries() {
        let Some(base) = e.name.strip_suffix(".index") else {
            continue;
        };
        if e.kind == Kind::ADJACENCY_INDEX {
            if let Some(c) = check_adjacency(file, base, memory, Some(&mut declared), report)? {
                checked.insert(base.to_owned(), c);
            }
        } else if e.kind == Kind::RESULT_ADJACENCY_INDEX {
            check_adjacency(file, base, memory, None, report)?;
        }
    }
    for (name, out) in &checked {
        let Some(base) = name.strip_suffix(".out") else {
            continue;
        };
        let Some(inn) = checked.get(&format!("{base}.in")) else {
            continue;
        };
        if out.facts.events != inn.facts.events {
            report.problem(
                Some(&format!("{base}.in.index")),
                format!("the in-adjacency and {base}.out differ in their events"),
            );
        } else if out.facts.nodes != inn.facts.nodes
            || out.facts.entries != inn.facts.entries
            || out.scan.forward != inn.scan.backward
        {
            report.problem(
                Some(&format!("{base}.in.data")),
                format!("the in-adjacency is not the transpose of {base}.out"),
            );
        }
    }
    report.adjacencies = checked.into_values().map(|c| c.facts).collect();
    Ok(())
}

fn check_adjacency<S: ByteSource + Sync>(
    file: &Container<S>,
    base: &str,
    memory: &Memory,
    declared: Option<&mut Declared>,
    report: &mut Report,
) -> Result<Option<Checked>, ReadError> {
    let (index_name, data_name) = (format!("{base}.index"), format!("{base}.data"));
    let events_name = format!("{base}.events");
    let (Some(index_entry), Some(data_entry)) = (file.get(&index_name), file.get(&data_name))
    else {
        return Ok(None);
    };
    for name in [&index_name, &data_name] {
        if let Err(e) = file.section(name) {
            report.problem(Some(name), e.to_string());
            return Ok(None);
        }
    }
    let unchecked = |report: &mut Report| {
        report.unchecked.push(format!(
            "{base}: its structure (not enough memory for its buffers)"
        ));
    };
    let index = match AdjacencyIndex::open(file.source(), index_entry, memory) {
        Ok(index) => index,
        Err(IndexError::Read(e)) => return Err(e),
        Err(IndexError::Memory(_)) => {
            unchecked(report);
            return Ok(None);
        }
        // The hash of the section is a problem that `check_sections` may have found.
        Err(IndexError::Damaged) if report.names(&index_name) => return Ok(None),
        Err(e) => {
            report.problem(Some(&index_name), e.to_string());
            return Ok(None);
        }
    };
    // Before anything is read by the entries that the index gives: a data part of its
    // length has a byte or more for each, so that the work follows the length of the file.
    let data = Bytes::of(file.source(), data_entry);
    if data.len != index.data_bytes() {
        let e = FormatError::Length {
            expected: index.data_bytes(),
            actual: data.len,
        };
        report.problem(Some(&data_name), e.to_string());
        return Ok(None);
    }
    // A result's adjacency declares nothing.
    let graph = declared.is_some();
    let params = declared.and_then(|declared| {
        let record = index_entry.provenance.as_ref()?;
        declared
            .entry(Arc::clone(record))
            .or_insert_with(|| file.read_provenance(record).ok().map(|p| p.parameters))
            .as_ref()
    });
    let summed = params.is_some_and(is_summed);
    if summed && index.has_events() {
        report.problem(Some(&index_name), SUMMED_EVENTS.to_string());
        return Ok(None);
    }
    let mut events_held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
    let events_bytes = match (index.has_events(), file.get(&events_name)) {
        (false, None) => None,
        (false, Some(_)) => {
            report.problem(
                Some(&events_name),
                format!("an events section, but {index_name} does not announce one"),
            );
            None
        }
        (true, None) => {
            report.problem(
                Some(&index_name),
                format!("it announces an events section, and {events_name} is missing"),
            );
            return Ok(None);
        }
        (true, Some(entry)) => {
            let bytes = match whole(file.source(), entry, &mut events_held) {
                Ok(bytes) => bytes,
                Err(Stop::Read(e)) => return Err(e),
                Err(_) => {
                    unchecked(report);
                    return Ok(None);
                }
            };
            // A parsed section holds its words and select samples, which take fewer bytes
            // than the words they sample.
            if events_held.try_grow(entry.len.saturating_mul(2)).is_err() {
                unchecked(report);
                return Ok(None);
            }
            Some(bytes)
        }
    };
    let events = match events_bytes
        .as_deref()
        .map(|b| AdjacencyEvents::parse(b, &index))
    {
        Some(Ok(events)) => match events.check() {
            Ok(()) => Some(events),
            Err(e) => {
                report.problem(Some(&events_name), e.to_string());
                return Ok(None);
            }
        },
        Some(Err(e)) => {
            report.problem(Some(&events_name), e.to_string());
            return Ok(None);
        }
        None => None,
    };
    let counts = match &events {
        Some(events) => Counts::Events(events),
        None if summed => {
            match Counts::summed(file.source(), |n| file.get(n), base, index.entries()) {
                Ok(counts) => counts,
                Err(ColumnError::Read(e @ ReadError::Backend(_))) => return Err(e),
                Err(e) => {
                    let column = counts_section(base, summed);
                    // Its record says that the graph has the column.
                    let missing = file.get(&column).is_none();
                    let section = if missing { &index_name } else { &column };
                    report.problem(Some(section), e.to_string());
                    return Ok(None);
                }
            }
        }
        None => Counts::One,
    };
    let identified = graph && base == GRAPH_ADJACENCY;
    let pass = Pass {
        digest: identified,
        sums: true,
    };
    // One value, whose fields drop in order: the scan, then its reservation.
    let scanned = match scan(&index, &data, &counts, memory, pass) {
        Ok(scanned) => scanned,
        Err(Stop::Bad(node, what)) => {
            report.problem(Some(&data_name), format!("node {node}: {what}"));
            return Ok(None);
        }
        Err(Stop::BadCounts(node, what)) => {
            let section = counts_section(base, summed);
            report.problem(Some(&section), format!("node {node}: {what}"));
            return Ok(None);
        }
        Err(Stop::Budget(_) | Stop::TooLarge(_)) => {
            unchecked(report);
            return Ok(None);
        }
        Err(Stop::Read(e)) => return Err(e),
    };
    let scan = &scanned.0;
    if !graph {
        // A result's adjacency is an undirected graph whose loops are kept.
        if scan.forward != scan.backward {
            report.problem(Some(&data_name), "the lists are not symmetric");
        }
        return Ok(None);
    }
    check_stats(file, base, (&index, &data), scan, memory, report)?;
    let param = |key: &str| params.and_then(|p| p.get(key)).map(String::as_str);
    match param("self_loops") {
        Some("drop") if scan.lists.loops > 0 => report.problem(
            Some(&data_name),
            format!(
                "{} self-loops, but the graph was built with self-loops dropped",
                scan.lists.loops
            ),
        ),
        Some("drop" | "keep") => {}
        _ => report.unchecked.push(format!(
            "{base}: self-loops (its provenance does not say whether they were kept)"
        )),
    }
    // An in-adjacency is checked against its out-adjacency, not for symmetry.
    if !base.ends_with(".in") {
        match param("directed") {
            Some("false") if scan.forward != scan.backward => report.problem(
                Some(&data_name),
                "the lists are not symmetric, but the graph is undirected",
            ),
            Some("false" | "true") => {}
            _ => report.unchecked.push(format!(
                "{base}: symmetry (its provenance does not say whether the graph is directed)"
            )),
        }
    }
    if identified {
        let made_for = |counts: Option<&Entry>| {
            let sections = sections_hash(index_entry, data_entry, counts);
            param("graph.sections") == Some(&*hex(&sections))
        };
        match (param("directed"), param("graph")) {
            (_, None) if params.is_some() => report.problem(
                Some(&index_name),
                "its provenance holds no graph identity (`graph`)",
            ),
            (_, Some(_)) if summed && made_for(None) => report.unchecked.push(format!(
                "{base}: the graph identity (an earlier version of Everygraph computed it, \
                 without the rows of each pair; no result is served from this file until it is \
                 built again from its input)"
            )),
            (_, Some(_)) if !made_for(file.get(&counts_section(base, summed))) => {
                report.problem(
                    Some(&index_name),
                    "its provenance gives the identity of other sections (`graph.sections`)",
                );
            }
            (Some(directed @ ("false" | "true")), Some(stored)) => {
                let found = graph_identity(
                    u64::from(index.nodes()),
                    directed == "true",
                    index.entries(),
                    scan.rows,
                    &scan.leaves,
                );
                if found.to_string() != stored {
                    report.problem(
                        Some(&index_name),
                        format!(
                            "its provenance gives the graph identity {stored}, its lists {found}"
                        ),
                    );
                }
            }
            _ => report.unchecked.push(format!(
                "{base}: the graph identity (its provenance does not give it, or does not say \
                 whether the graph is directed)"
            )),
        }
    }
    // The counts are kept; the leaves are freed before their reservation is released.
    let (mut scan, groups) = scanned;
    scan.leaves = Vec::new();
    drop(groups);
    Ok(Some(Checked {
        facts: AdjacencyFacts {
            name: base.to_owned(),
            nodes: index.nodes(),
            entries: index.entries(),
            events: events.as_ref().map(AdjacencyEvents::events),
            multiplicity_max: match &events {
                Some(e) => e.multiplicities().map_or(0, |m| m.max().unwrap_or(0)),
                None => u64::from(index.entries() > 0),
            },
        },
        scan,
    }))
}

/// The `.stats` section of the adjacency `base`, when it has one, against the counts of
/// its lists: `index`, what `scan` found, and the size of its in-lists counted from
/// `data`. A record of a version this reader does not know is
/// noted as unchecked, as readers ignore it; one counted from other sections is a
/// problem, though readers ignore it too.
fn check_stats<S: ByteSource>(
    file: &Container<S>,
    base: &str,
    (index, data): (&AdjacencyIndex, &Bytes<'_, S>),
    scan: &Scan,
    memory: &Memory,
    report: &mut Report,
) -> Result<(), ReadError> {
    let name = format!("{base}.stats");
    let Some(entry) = file.get(&name).filter(|e| e.kind == Kind::ADJACENCY_STATS) else {
        return Ok(());
    };
    let unknown = |report: &mut Report| {
        report.unchecked.push(format!(
            "{name}: a record this reader does not know, which readers ignore"
        ));
    };
    if entry.len > widen(MAX_SECTION_BYTES) {
        unknown(report);
        return Ok(());
    }
    // The section and the counts, and the counts that it holds beside them.
    let heap = STATS_HEAP_BYTES + DegreeProfile::heap_bytes_for(index.nodes());
    let mut held = Reservation::empty(memory, PURPOSE, MemoryKind::Anonymous);
    if held.try_grow(widen(heap)).is_err() {
        report.unchecked.push(format!(
            "{name}: its counts (not enough memory to count them)"
        ));
        return Ok(());
    }
    let mut bytes = vec![0; small(entry.len)];
    file.source().read_at(entry.offset, &mut bytes)?;
    let hash = |name: String| file.get(&name).map_or([0; 32], |e| e.hash);
    let binding = AdjacencyStats::binding(
        &hash(format!("{base}.index")),
        &hash(format!("{base}.data")),
    );
    let stored = match AdjacencyStats::parse(&bytes, index, &binding) {
        Ok(Some(stored)) => stored,
        Ok(None) => {
            if AdjacencyStats::is_known(&bytes, index.nodes()) {
                report.problem(
                    Some(&name),
                    "it was counted from other index or data sections",
                );
            } else {
                unknown(report);
            }
            return Ok(());
        }
        Err(e) => {
            report.problem(Some(&name), e.to_string());
            return Ok(());
        }
    };
    let in_lists = match in_lists(index, data, memory) {
        Ok(in_lists) => in_lists,
        Err(Stop::Read(e)) => return Err(e),
        // The scan has read this list and found it sound.
        Err(Stop::Bad(node, _)) => {
            let what = format!("node {node}: its list changed while it was checked");
            report.problem(Some(&format!("{base}.data")), what);
            return Ok(());
        }
        Err(_) => {
            report.unchecked.push(format!(
                "{name}: the size of the in-lists (not enough memory to count it)"
            ));
            stored.in_lists()
        }
    };
    let counted = AdjacencyStats::new(DegreeProfile::of(index), scan.lists, in_lists);
    let differ = stored.differences(&counted);
    if !differ.is_empty() {
        report.problem(
            Some(&name),
            format!("its {} differ from the lists", differ.join(", ")),
        );
    }
    Ok(())
}
