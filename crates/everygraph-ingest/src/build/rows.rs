// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The input, block by block: its keys for the identifier dictionary, then its rows as
//! pairs of node ids, then the items each row sends to the lists of its ends.

use std::convert::Infallible;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryError, MemoryKind, NodeArray, ReadError,
    Reservation, Rounding, par, usize_of, widen,
};
use xxhash_rust::xxh3::xxh3_64;

use super::columns::FromRow;
use super::layout::Lengths;
use super::needs::cut::{Held, Pass, Stage};
use super::needs::{Identifiers, Known, MappedRows, TALLIES, tallies_bytes};
use super::types::{Found, Sets};
use super::{BuildError, BuildPhase, GraphOptions, ONE, Progress, SelfLoops, buffer};
use crate::ids::{
    Batches, Buf, Collected, DictionaryError, IdColumnType, InvalidKeys, Key, KeyKind, KeySource,
    Keys, Named,
};
#[cfg(doc)]
use crate::table::BlockSizes;
use crate::table::{Columns, Counts, EdgeTable, Edges, Say, Tallies, Tally as _};
use crate::text::{IdType, OnInvalid, SCRATCH_IN_MEMORY};

/// The input as the sets of the dictionary read it ([`SetKeys`]). It
/// keeps each block's tally, reserved for the whole first pass, and fingerprint, and
/// reports the first full read as the `reading` phase.
pub(super) struct TableKeys<'r, E: EdgeTable> {
    table: &'r E,
    in_flight: &'r InFlight<'r, E>,
    blocks: usize,
    fingerprints: &'r Fingerprints,
    tallies: Mutex<(Tallies<E::Tally>, Reservation)>,
    first_reads: AtomicUsize,
    /// The rows of edges.
    rows: AtomicU64,
    /// The rows from an identifier to itself.
    loops: AtomicU64,
    /// The threads the build goes on with.
    threads: AtomicUsize,
    read: Columns,
    /// The kind of each set, once some identifiers were found not to fit it.
    kinds: OnceLock<Vec<KeyKind>>,
    progress: &'r dyn Progress,
    held: &'r Stage,
}

impl<'r, E: EdgeTable> TableKeys<'r, E> {
    pub(super) fn new(
        in_flight: &'r InFlight<'r, E>,
        fingerprints: &'r Fingerprints,
        threads: NonZeroUsize,
        progress: &'r dyn Progress,
        (held, memory): (&'r Stage, &Memory),
    ) -> Result<Self, MemoryError> {
        let blocks = fingerprints.blocks();
        let table = in_flight.table;
        let bytes = Self::tallies_on(threads, table, blocks);
        let reserved = memory.reserve(TALLIES, MemoryKind::Anonymous, bytes)?;
        Ok(Self {
            table,
            in_flight,
            blocks,
            fingerprints,
            tallies: Mutex::new((table.tallies(blocks), reserved)),
            first_reads: AtomicUsize::new(0),
            rows: AtomicU64::new(0),
            loops: AtomicU64::new(0),
            threads: AtomicUsize::new(threads.get()),
            read: table.columns(),
            kinds: OnceLock::new(),
            progress,
            held,
        })
    }

    /// Gives no more the rows whose source or target does not fit the one of `kinds` of its set:
    /// such a row is not read, its other identifier is no node for it, and nothing is remarked of
    /// it.
    pub(super) fn only(&self, kinds: Vec<KeyKind>) {
        let _ = self.kinds.set(kinds);
    }

    /// The sets of the dictionary: where the rows give the types, the table is read for them.
    pub(super) fn sets(&self) -> Result<Sets, BuildError> {
        if self.read.types.is_none() {
            return Ok(Sets::of(&self.read, Vec::new()));
        }
        self.held.enter(Pass::Reading);
        self.in_flight.fill()?;
        let found = Mutex::new(Found::default());
        par::with_threads(self.threads(), || {
            each_block(self.blocks, |block| {
                let mut of_block = Found::default();
                self.read(block, None, |edges, _| {
                    of_block.add(edges, &self.read)?;
                    Ok(0)
                })?;
                lock(&found).merge(of_block, &self.read)?;
                Ok(BlockCounts::default())
            })
        })
        .map_err(DictionaryError::from)??;
        self.in_flight.give_back();
        let found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
        Ok(Sets::of(&self.read, found.sorted().0))
    }

    /// The keys of the set `set` of `sets`, which is built after the sets `before`.
    pub(super) fn of<'k>(
        &'k self,
        (sets, set): (&'k Sets, usize),
        before: &'k [Known],
    ) -> SetKeys<'k, 'r, E> {
        SetKeys {
            keys: self,
            sets,
            set,
            before,
        }
    }

    /// What the tallies of `blocks` blocks of `table` hold while `threads` threads read.
    fn tallies_on(threads: NonZeroUsize, table: &E, blocks: usize) -> u64 {
        tallies_bytes(
            widen(blocks),
            widen(threads.get().min(blocks)),
            &table.block_sizes(),
        )
    }

    /// The threads the build goes on with.
    pub(super) fn threads(&self) -> NonZeroUsize {
        NonZeroUsize::new(self.threads.load(Ordering::Relaxed)).unwrap_or(ONE)
    }

    /// Goes on with `threads` threads, no more than before: what the others read in is
    /// given back. Called between two reads.
    fn go_on_with(&self, threads: NonZeroUsize) {
        self.threads.store(threads.get(), Ordering::Relaxed);
        self.in_flight.keep(threads.get());
        let bytes = Self::tallies_on(threads, self.table, self.blocks);
        let (_, held) = &mut *lock(&self.tallies);
        held.shrink(held.bytes().saturating_sub(bytes));
    }

    /// The rows from an identifier to itself.
    pub(super) fn loops(&self) -> u64 {
        self.loops.load(Ordering::Relaxed)
    }

    /// What the tallies of every block add up to.
    pub(super) fn summarize(self) -> Result<Counts, BuildError> {
        let (tallies, held) = self
            .tallies
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        if everygraph_core::stage::fault(21) {
            std::mem::forget(held);
        }
        self.table.summarize(tallies.into_tallies())
    }
}

/// The keys of a set of the dictionary: the source and target keys of every row, in input order,
/// and those of the table of nodes before them; of two types of node, those of one end, and of
/// types that the rows give, those of the ends of one. The position of a key is that of its row,
/// twice it where a row has two and one more for a target.
pub(super) struct SetKeys<'k, 'r, E: EdgeTable> {
    keys: &'k TableKeys<'r, E>,
    sets: &'k Sets,
    /// Which of them it is.
    set: usize,
    /// The sets built before this one.
    before: &'k [Known],
}

impl<E: EdgeTable> SetKeys<'_, '_, E> {
    /// `invalid` with the positions of the keys of both ends.
    pub(super) fn in_the_table(&self, mut invalid: InvalidKeys) -> InvalidKeys {
        if let Some(end) = self.sets.end(self.set) {
            for key in &mut invalid.first {
                key.position = 2 * key.position + widen(end);
            }
        }
        invalid
    }
}

impl<E: EdgeTable> KeySource for SetKeys<'_, '_, E> {
    fn column(&self) -> IdColumnType {
        self.keys.read.ids[self.sets.end(self.set).unwrap_or(0)].column()
    }

    fn chunks(&self) -> usize {
        self.keys.blocks
    }

    fn threads(&self) -> Option<NonZeroUsize> {
        Some(self.keys.threads())
    }

    fn fewer_threads(&self, threads: NonZeroUsize) -> bool {
        let fewer = self.keys.progress.fewer_threads(threads);
        if fewer {
            self.keys.go_on_with(threads);
        }
        fewer
    }

    fn begin(&self) -> Result<(), DictionaryError> {
        Ok(self.keys.in_flight.fill()?)
    }

    fn end(&self) {
        self.keys.in_flight.give_back();
        self.keys.held.enter(Pass::Building);
    }

    fn reads(&self) {
        self.keys.held.enter(Pass::Reading);
    }

    fn collected(&self, collected: &Collected) -> Result<(), DictionaryError> {
        let keys = self.keys;
        let mut sets = self.before.to_vec();
        sets.push(Known::Collected(*collected));
        all_sets(self.set, &mut sets);
        let memory = &keys.in_flight.memory;
        let read = Identifiers {
            sets: &sets,
            set: self.set,
            blocks: widen(keys.blocks),
            rows: keys.rows.load(Ordering::Relaxed),
            loops: keys.loops(),
            rounding: memory.pages().rounding(),
            available: keys.held.available(),
            threads: keys.threads(),
        };
        keys.go_on_with(keys.progress.identifiers(&read)?);
        Ok(())
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        self.keys.read_chunk(chunk, (self.sets, self.set), f)
    }
}

/// PROTOTYPE of #1226: what a run with the fault 40 finds of each set, which one with the fault 41
/// says at its first checkpoint, as if one read had found it.
fn all_sets(set: usize, sets: &mut Vec<Known>) {
    static READ: Mutex<Vec<Known>> = Mutex::new(Vec::new());
    let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    if everygraph_core::stage::fault(40) {
        read.truncate(set);
        read.extend(sets.last());
    }
    if everygraph_core::stage::fault(41) {
        sets.extend(read.iter().skip(set + 1));
    }
    if everygraph_core::stage::fault(42) {
        let of = read.iter().skip(set + 1).map(|known| match known {
            Known::Collected(keys) => Known::Collected(keys.counted_alone()),
            Known::Kept { .. } => *known,
        });
        sets.extend(of);
    }
}

impl<E: EdgeTable> TableKeys<'_, E> {
    /// Gives `f` the keys of block `chunk` that are of the set `set` of `sets`.
    fn read_chunk(
        &self,
        chunk: usize,
        (sets, set): (&Sets, usize),
        f: &mut Batches<'_>,
    ) -> Result<(), DictionaryError> {
        let kinds = self.kinds.get().map(|kinds| &kinds[..]);
        let column = self.read.ids.map(IdType::column);
        if let Sets::Rows(_) = sets {
            // An identifier that no set takes is too long for all, whatever their kinds.
            let any = kinds.map(|kinds| match column[0] {
                IdColumnType::Utf8 => [KeyKind::Bytes; 2],
                _ => [kinds[0]; 2],
            });
            return self.read(chunk, any, |edges, at| {
                let (mut of_rows, ends) = (sets.of_rows(edges), edges.ends());
                // The rows from `first` on whose ends of this set are the same.
                let (mut first, mut taken) = (0, [false; 2]);
                for row in 0..=edges.len() {
                    let mut of_set = [false; 2];
                    if row < edges.len() {
                        let of_row = of_rows.of(row)?;
                        let fits = |kinds: &[KeyKind]| {
                            let fits = |end: usize| {
                                kinds[of_row[end]].accepts(column[end], ends[end].key(row))
                            };
                            fits(0) && fits(1)
                        };
                        if of_row.contains(&set) && kinds.is_none_or(fits) {
                            of_set = of_row.map(|of_end| of_end == set);
                        }
                    }
                    if of_set == taken {
                        continue;
                    }
                    if taken != [false; 2] {
                        let keys = [0, 1].map(|end| {
                            let past = if taken[end] { row } else { first };
                            ends[end].of(first..past)
                        });
                        f(2 * (at + widen(first)), &keys)?;
                    }
                    (first, taken) = (row, of_set);
                }
                Ok(0)
            });
        }
        let end = sets.end(set);
        let kinds = kinds.map(|kinds| [kinds[0], kinds[sets.count() - 1]]);
        let of_nodes = chunk < self.table.node_blocks();
        // The ends of a row whose keys are given.
        let ends = match end {
            Some(end) => end..end + 1,
            None if of_nodes => 0..1,
            None => 0..2,
        };
        // Of nodes and edges in one set, those of the edges take two positions a row.
        let step = if end.is_some() { 1 } else { 2 };
        let first_row = self.table.first_row(chunk);
        self.read(chunk, kinds, |edges, at| {
            let columns = edges.ends();
            let width = widen(ends.len());
            // The rows of nodes whose identifier does not fit the kind: of those of edges, the
            // passes over the rows count them.
            let mut misfits = 0;
            // The rows that fit, in runs: all of them, but for a kind that some do not.
            let misfit = |kinds: [KeyKind; 2], rows: Range<usize>| {
                let fits = |row| {
                    let fits = |end: usize| kinds[end].accepts(column[end], columns[end].key(row));
                    (0..2).all(fits)
                };
                rows.into_iter().find(|&row| !fits(row))
            };
            let mut first = 0;
            while first < edges.len() {
                let end = kinds.and_then(|kinds| misfit(kinds, first..edges.len()));
                let end = end.unwrap_or(edges.len());
                if first < end {
                    let position = step * first_row + width * (at - first_row + widen(first));
                    let rows = columns.map(|keys| keys.of(first..end));
                    f(position, &rows[ends.clone()])?;
                }
                misfits += u64::from(end < edges.len());
                first = end + 1;
            }
            Ok(if of_nodes { misfits } else { 0 })
        })
    }

    /// Reads block `chunk` and gives `each` its rows, a batch at a time with the position of the
    /// first: those with a problem of their own, or an identifier that none of `kinds` takes, are
    /// not remarked on. `each` returns how many of them it takes for invalid.
    fn read(
        &self,
        chunk: usize,
        kinds: Option<[KeyKind; 2]>,
        mut each: impl FnMut(&Edges<'_>, u64) -> Result<u64, DictionaryError>,
    ) -> Result<(), DictionaryError> {
        super::go_on(self.progress)?;
        let mut lent = self.in_flight.take()?;
        let (buffers, _) = lent.parts();
        let mut digest = Digest::default();
        let (mut loops, mut misfits) = (0, 0);
        let mut at = self.table.first_row(chunk);
        let mut tally = (self.table).read_block(chunk, buffers, Say::All(kinds), |edges| {
            super::go_on(self.progress)?;
            loops += digest.add(&edges);
            misfits += each(&edges, at)?;
            at += widen(edges.len());
            Ok::<_, DictionaryError>(())
        })?;
        if !self.fingerprints.check(chunk, digest) {
            return Err(BuildError::InputChanged.into());
        }
        tally.reject(misfits);
        let of_nodes = chunk < self.table.node_blocks();
        let rows = if of_nodes { 0 } else { tally.rows() };
        let first = lock(&self.tallies).0.record(chunk, tally);
        if first {
            // One identifier in two types is two nodes.
            let loops = if self.read.node_types.is_some() {
                0
            } else {
                loops
            };
            self.loops.fetch_add(loops, Ordering::Relaxed);
            let total = self.rows.fetch_add(rows, Ordering::Relaxed) + rows;
            self.progress.advance(BuildPhase::Reading, 1);
            if self.first_reads.fetch_add(1, Ordering::Relaxed) + 1 == self.blocks {
                self.progress.end(BuildPhase::Reading, total);
                self.progress.begin(BuildPhase::Identifiers, None);
            }
        }
        Ok(())
    }
}

/// A digest of each block's identifiers, taken the first time the block is read and
/// compared every later time: a block that changed between passes would send other
/// items, and a key that is not in the dictionary maps to some other node's id.
/// Beside them, the scratch that is there before the build, where that is held in memory.
pub(super) struct Fingerprints {
    digests: NodeArray<AtomicU64>,
    scratch: Option<Reservation>,
}

/// What [`Fingerprints`] reserve.
const DIGESTS: &str = "block digests";

impl Fingerprints {
    /// Of `blocks` blocks, none read yet, beside `scratch` bytes of scratch held in memory.
    pub(super) fn new(
        held: &Stage,
        blocks: usize,
        scratch: Option<u64>,
    ) -> Result<Self, MemoryError> {
        let memory = held.at(Held::Scratch);
        Ok(Self {
            scratch: scratch
                .map(|b| memory.reserve(SCRATCH_IN_MEMORY, MemoryKind::Anonymous, b))
                .transpose()?,
            digests: NodeArray::try_from_fn(held.at(Held::Digests), DIGESTS, blocks, |_| {
                AtomicU64::new(0)
            })?,
        })
    }

    pub(super) fn blocks(&self) -> usize {
        self.digests.len()
    }

    /// Bytes they reserve.
    pub(super) fn reserved_bytes(&self) -> u64 {
        self.digests.reserved_bytes() + self.scratch().unwrap_or(0)
    }

    /// Of these bytes, those of the scratch where that is held in memory.
    pub(super) fn scratch(&self) -> Option<u64> {
        self.scratch.as_ref().map(Reservation::bytes)
    }

    /// The digests of `file`, which was written as these are read ([`ByteSource`]), in `memory`,
    /// as [`new`](Self::new).
    ///
    /// # Errors
    ///
    /// [`BuildError::InputChanged`] unless it holds a whole number of digests, none of them 0 (a
    /// block never read); [`BuildError::Budget`] if they do not fit; [`BuildError::Scratch`] if it
    /// cannot be read.
    #[cfg(feature = "native")]
    pub(super) fn read(
        held: &Stage,
        file: &impl ByteSource,
        scratch: Option<u64>,
    ) -> Result<Self, BuildError> {
        let blocks = file.len() / widen(size_of::<u64>());
        let whole = file.len().is_multiple_of(widen(size_of::<u64>()));
        let blocks = usize::try_from(blocks).ok().filter(|_| whole);
        let blocks = blocks.ok_or(BuildError::InputChanged)?;
        let read = Self::new(held, blocks, scratch)?;
        let mut piece = [0; 512 * size_of::<u64>()];
        for start in (0..blocks).step_by(512) {
            let piece = &mut piece[..size_of::<u64>() * (blocks - start).min(512)];
            (file.read_at(widen(start * size_of::<u64>()), piece))
                .map_err(BuildError::scratch_read)?;
            for (block, digest) in (start..).zip(piece.as_chunks().0) {
                let digest = u64::from_le_bytes(*digest);
                if digest == 0 {
                    return Err(BuildError::InputChanged);
                }
                read.digests[block].store(digest, Ordering::Relaxed);
            }
        }
        Ok(read)
    }

    /// Records `digest`, of block `block`, or compares it with the one recorded;
    /// `false` if they differ.
    fn check(&self, block: usize, digest: Digest) -> bool {
        let digest = digest.finish();
        match self.digests[block].compare_exchange(0, digest, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => true,
            Err(earlier) => earlier == digest,
        }
    }
}

/// The digests as they are kept, 8 bytes each, little-endian.
impl ByteSource for Fingerprints {
    fn len(&self) -> u64 {
        widen(self.digests.len() * size_of::<u64>())
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        let len = widen(buf.len());
        let start = usize::try_from(offset).ok();
        let last = start.and_then(|start| start.checked_add(buf.len()));
        let (Some(start), true) = (start, last.is_some_and(|last| widen(last) <= self.len()))
        else {
            return Err(ReadError::OutOfBounds {
                offset,
                len,
                source_len: self.len(),
            });
        };
        for (byte, at) in buf.iter_mut().zip(start..) {
            let digest = self.digests[at / size_of::<u64>()].load(Ordering::Relaxed);
            *byte = digest.to_le_bytes()[at % size_of::<u64>()];
        }
        Ok(())
    }
}

/// The digest of a block's identifiers, taken row by row, so that it does not depend
/// on how the block was cut into batches: of a column that is coded, the values of its
/// dictionary once, and then their codes.
#[derive(Default)]
struct Digest {
    state: u64,
    rows: u64,
    /// Whether the dictionaries of the two columns were met.
    dictionaries: [bool; 2],
}

impl Digest {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;

    fn id(key: Key<'_>) -> u64 {
        match key {
            Key::UInt(id) => id,
            Key::Int(id) => u64::from_ne_bytes(id.to_ne_bytes()),
            Key::Bytes(id) => xxh3_64(id),
        }
    }

    /// Adds the rows of `edges`, and returns those from an identifier to itself, of one type.
    fn add(&mut self, edges: &Edges<'_>) -> u64 {
        let loops = self.add_ids(edges);
        let Some([sources, targets]) = edges.types else {
            return loops;
        };
        let mut loops = 0;
        for row in 0..edges.len() {
            let (source, target) = (sources.key(row), targets.key(row));
            self.mix(Self::id(source));
            self.mix(Self::id(target));
            loops += u64::from(source == target && edges.source.key(row) == edges.target.key(row));
        }
        loops
    }

    fn add_ids(&mut self, edges: &Edges<'_>) -> u64 {
        let mut loops = 0;
        self.rows += widen(edges.len());
        let coded = [edges.source, edges.target].map(Keys::coded);
        if coded.iter().all(Option::is_none) {
            let Ok(()) = edges.source.rows(
                edges.target,
                #[inline(always)]
                |_, source, target| {
                    self.mix(Self::id(source));
                    self.mix(Self::id(target));
                    loops += u64::from(source == target);
                    Ok::<_, Infallible>(())
                },
            );
            return loops;
        }
        for (column, coded) in coded.into_iter().enumerate() {
            if let Some((values, _)) = coded
                && !std::mem::replace(&mut self.dictionaries[column], true)
            {
                (0..values.len()).for_each(|row| self.mix(Self::id(values.key(row))));
            }
        }
        for row in 0..edges.len() {
            let keys = [edges.source.key(row), edges.target.key(row)];
            for (key, coded) in keys.into_iter().zip(coded) {
                self.mix(coded.map_or_else(|| Self::id(key), |(_, codes)| codes[row].into()));
            }
            loops += u64::from(keys[0] == keys[1]);
        }
        loops
    }

    fn mix(&mut self, x: u64) {
        self.state = (self.state.rotate_left(23) ^ x).wrapping_mul(Self::K);
    }

    /// The digest, never 0 (the mark of a block not read yet).
    fn finish(mut self) -> u64 {
        self.mix(self.rows);
        self.state | 1
    }
}

/// What one pass over a block counted.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct BlockCounts {
    pub(super) rows: u64,
    /// Rows whose source or target is not of the dictionary's kind (left out).
    pub(super) rejected: u64,
    /// Loop rows, dropped under `self_loops="drop"`.
    pub(super) dropped_loops: u64,
}

impl BlockCounts {
    fn add(&mut self, of: Self) {
        self.rows += of.rows;
        self.rejected += of.rejected;
        self.dropped_loops += of.dropped_loops;
    }
}

/// The rows of the input as pairs of node ids, with what their items carry (`T`),
/// block by block.
pub(super) struct Rows<'a, 'd, E: EdgeTable, D, T: FromRow> {
    table: &'a E,
    dictionary: &'a [Named<'d, D>],
    /// Which of them has the source of a row, and its target.
    sets: Sets,
    graph: GraphOptions,
    fingerprints: &'a Fingerprints,
    progress: &'a dyn Progress,
    on_invalid: OnInvalid,
    in_flight: InFlight<'a, E>,
    /// The mapped pairs of each block, piece by piece, kept by the first pass when the
    /// budget holds them, so that the next passes neither parse nor look up again; with
    /// what they hold reserved.
    cache: Option<(Vec<OnceLock<MappedBlock<T>>>, Reservation)>,
}

/// The rows the counting pass may keep mapped, and the bytes of the counts it makes
/// beside them ([`kept_bytes`]).
#[derive(Clone, Copy, Debug)]
pub(super) struct Cache {
    pub(super) rows: u64,
    pub(super) counts: u64,
}

/// The rows of a block whose two keys are in the dictionary: `source << 32 | target`,
/// and what the row's items carry.
type Mapped<T> = Buf<(u64, <T as FromRow>::Payload)>;

/// The mapped rows of a block, piece by piece.
type MappedBlock<T> = Vec<Mapped<T>>;

/// Bytes the cache of [`Rows`] holds per row.
pub(super) fn cache_bytes_per_row<T: FromRow>() -> u64 {
    widen(size_of::<(u64, T::Payload)>())
}

/// Bytes the cache of [`Rows`] holds beside each block's pieces: the block's place, and
/// for each piece three places in the block's list, which holds its old and its new
/// places while it grows, each up to twice its pieces.
const PLACE: u64 = widen(size_of::<OnceLock<MappedBlock<u32>>>());
const PIECE_PLACES: u64 = 3 * widen(size_of::<Mapped<u32>>());

/// Bytes the cache of [`Rows`] holds for rows of `cache` bytes in all, in at most `pieces`
/// pieces of `blocks` blocks: the rows, what `rounding` adds to the block of each piece (to
/// those it rounds, of `rounding.from` bytes or more), and the lists of the pieces. `None`
/// when they take more than an eighth of the `available` bytes, left beside the other
/// holders of the counting pass: then they are not kept for the passes after it, so that
/// the pass holds them in any budget that holds it without them.
pub(super) fn kept_bytes(
    cache: u64,
    pieces: u64,
    blocks: u64,
    rounding: Rounding,
    available: u64,
) -> Option<u64> {
    let bytes = cache
        .saturating_add(rounding.most_of(pieces, cache))
        .saturating_add(pieces.saturating_mul(PIECE_PLACES))
        .saturating_add(blocks.saturating_mul(PLACE));
    (bytes <= available / 8).then_some(bytes)
}

/// Bytes the mapped rows of a batch of `table` hold.
pub(super) fn batch_bytes<E: EdgeTable, T: FromRow>(table: &E) -> u64 {
    (table.block_sizes().batch_rows).saturating_mul(cache_bytes_per_row::<T>())
}

/// The nodes of the values of the dictionaries of a block, of its source and of its target,
/// each looked up once: 0 for one that was not looked up, 1 for one that is none, else its node
/// and 2.
#[derive(Default)]
struct LookedUp([Vec<u64>; 2]);

impl LookedUp {
    /// Forgets the dictionaries of the block before.
    fn clear(&mut self) {
        self.0.iter_mut().for_each(Vec::clear);
    }

    /// Makes the room for the dictionaries of `edges`, where they are the first of the block.
    fn meet(&mut self, edges: &Edges<'_>) {
        for (nodes, keys) in self.0.iter_mut().zip([edges.source, edges.target]) {
            if let Some((values, _)) = keys.coded()
                && nodes.is_empty()
            {
                nodes.reserve_exact(values.len());
                nodes.resize(values.len(), 0);
            }
        }
    }
}

/// The blocks a pass reads at once, each in buffers of its own ([`EdgeTable::buffers`]),
/// reserved by the name that the table gives them ([`BlockSizes::name`]) before the pass
/// begins: one set per thread of the build, made when the pass begins
/// ([`fill`](Self::fill)), and kept from block to block until it ends ([`give_back`](Self::give_back), or the end of the `InFlight`). A
/// thread that finds none idle waits for one, so a larger pool reads no more blocks at
/// once; but a thread that already holds a set (a nested parallel loop), or finds none
/// made, gets one more, if the budget holds it, as it would otherwise wait for ever.
pub(super) struct InFlight<'r, E: EdgeTable> {
    table: &'r E,
    memory: Memory,
    name: &'static str,
    /// Bytes reserved for each block.
    bytes: u64,
    /// Of [`bytes`](Self::bytes), those from the budget's pages: the text and the rows a
    /// batch maps to.
    pages: u64,
    pool: Mutex<Pool<E::Buffers>>,
    returned: Condvar,
}

/// The sets of an [`InFlight`] not lent, how many exist, and how many
/// [`fill`](InFlight::fill) makes.
struct Pool<B> {
    idle: Vec<(B, LookedUp, Reservation)>,
    made: usize,
    sets: usize,
}

std::thread_local! {
    /// The [`InFlight`]s (by address) whose buffers this thread holds.
    static HOLDING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl<'r, E: EdgeTable> InFlight<'r, E> {
    /// The buffers of `threads` blocks of `table` (fewer if it has fewer blocks), with
    /// `batch_bytes` more for each, in `memory`, none made yet.
    pub(super) fn new(
        table: &'r E,
        memory: &Memory,
        threads: usize,
        blocks: usize,
        batch_bytes: u64,
    ) -> Self {
        let sets = threads.min(blocks);
        // Each buffer from the pages holds whole pages.
        let rounding = memory.pages().rounding().most(2);
        let sizes = table.block_sizes();
        Self {
            table,
            memory: memory.clone(),
            name: sizes.name,
            bytes: sizes.memory + sizes.looked_up() + batch_bytes + rounding,
            pages: sizes.pages + batch_bytes + rounding,
            pool: Mutex::new(Pool {
                idle: Vec::with_capacity(sets),
                made: 0,
                sets,
            }),
            returned: Condvar::new(),
        }
    }

    /// Makes the sets not made yet, all of them checked against the budget before any
    /// is made: a refusal names their sum.
    pub(super) fn fill(&self) -> Result<(), InsufficientBudget> {
        let mut pool = lock(&self.pool);
        let missing = pool.sets.saturating_sub(pool.made);
        let all = widen(missing).saturating_mul(self.bytes);
        let available = self.memory.available();
        if all > available {
            return Err(InsufficientBudget::new(self.name, all, available));
        }
        for _ in 0..missing {
            let held = self.make()?;
            pool.idle.push(held);
            pool.made += 1;
        }
        Ok(())
    }

    /// Bytes of the sets made that come from the budget's pages. The rest, the columns
    /// of a piece's rows, comes from the heap, which may keep it when it is freed.
    fn held(&self) -> u64 {
        widen(lock(&self.pool).made).saturating_mul(self.pages)
    }

    /// Gives back the idle sets, between passes.
    pub(super) fn give_back(&self) {
        let mut pool = lock(&self.pool);
        pool.made -= pool.idle.len();
        pool.idle.clear();
    }

    /// Keeps the sets of at most `threads` threads, for the passes from here: gives back
    /// the others, whose bytes it returns. Called between passes, when every set made is
    /// idle.
    fn keep(&self, threads: usize) -> u64 {
        let mut pool = lock(&self.pool);
        let kept = pool.made.min(threads);
        let given_back = pool.made - kept;
        pool.sets = pool.sets.min(threads);
        pool.made = kept;
        pool.idle.truncate(kept);
        widen(given_back).saturating_mul(self.bytes)
    }

    fn make(&self) -> Result<(E::Buffers, LookedUp, Reservation), InsufficientBudget> {
        let reservation = self
            .memory
            .reserve(self.name, MemoryKind::Anonymous, self.bytes)?;
        let buffers = self.table.buffers(&self.memory);
        Ok((buffers, LookedUp::default(), reservation))
    }

    /// Buffers for one block, given back when dropped: idle ones, or the next ones
    /// given back.
    fn take(&self) -> Result<Lent<'_, 'r, E>, InsufficientBudget> {
        let me = std::ptr::from_ref(self).addr();
        let nested = HOLDING.with(|h| h.borrow().contains(&me));
        let mut pool = lock(&self.pool);
        let held = loop {
            if let Some(held) = pool.idle.pop() {
                break held;
            }
            if nested || pool.made == 0 {
                let held = self.make()?;
                pool.made += 1;
                break held;
            }
            pool = self
                .returned
                .wait(pool)
                .unwrap_or_else(PoisonError::into_inner);
        };
        drop(pool);
        HOLDING.with(|h| h.borrow_mut().push(me));
        Ok(Lent {
            in_flight: self,
            held: Some(held),
        })
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Buffers lent by an [`InFlight`].
struct Lent<'i, 'r, E: EdgeTable> {
    in_flight: &'i InFlight<'r, E>,
    held: Option<(E::Buffers, LookedUp, Reservation)>,
}

impl<E: EdgeTable> Lent<'_, '_, E> {
    /// What the block is read in, and what is found of its dictionaries, of which nothing is
    /// yet.
    fn parts(&mut self) -> (&mut E::Buffers, &mut LookedUp) {
        let (buffers, looked_up, _) = self.held.as_mut().expect("held until dropped");
        looked_up.clear();
        (buffers, looked_up)
    }
}

impl<E: EdgeTable> Drop for Lent<'_, '_, E> {
    fn drop(&mut self) {
        let me = std::ptr::from_ref(self.in_flight).addr();
        HOLDING.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(at) = h.iter().position(|&i| i == me) {
                h.swap_remove(at);
            }
        });
        if let Some(held) = self.held.take() {
            lock(&self.in_flight.pool).idle.push(held);
            self.in_flight.returned.notify_one();
        }
    }
}

impl<'a, 'd, E: EdgeTable, D: ByteSource + Sync, T: FromRow> Rows<'a, 'd, E, D, T> {
    pub(super) fn new(
        input: &super::Input<'a, 'd, E, D>,
        graph: GraphOptions,
        progress: &'a dyn Progress,
        threads: usize,
        held: &Stage,
        cache: Option<Cache>,
    ) -> Result<Self, MemoryError> {
        let memory = held.at(Held::Blocks);
        let super::Input {
            table,
            dictionary,
            fingerprints,
            ..
        } = *input;
        let blocks = fingerprints.blocks();
        let in_flight = InFlight::new(table, memory, threads, blocks, batch_bytes::<E, T>(table));
        in_flight.fill()?;
        let kept = cache.and_then(|c| {
            // A map of its own per piece, in whole pages: a piece holds 32 Ki rows
            // (512 KiB), and the cache at most an eighth of the budget, so the maps
            // stay below `vm.max_map_count` up to a budget of about 256 GB.
            let pieces = (table.block_sizes()).most_batches(c.rows, widen(blocks));
            kept_bytes(
                c.rows.saturating_mul(cache_bytes_per_row::<T>()),
                pieces,
                widen(blocks),
                memory.pages().rounding(),
                held.available().saturating_sub(c.counts),
            )
        });
        let cache = match kept {
            Some(bytes) => {
                let memory = held.at(Held::Rows);
                let reservation = memory.reserve("mapped rows", MemoryKind::Anonymous, bytes)?;
                Some(((0..blocks).map(|_| OnceLock::new()).collect(), reservation))
            }
            None => None,
        };
        Ok(Self {
            table,
            dictionary: dictionary.sets(),
            sets: Sets::built(&table.columns(), dictionary.sets()),
            graph,
            fingerprints,
            progress,
            on_invalid: table.columns().on_invalid,
            in_flight,
            cache,
        })
    }

    /// Keeps, for the passes from here, what `threads` threads read in, no more than
    /// before, and the rows the first pass mapped as `rows` says: a pass without them reads
    /// again. Returns the bytes given back.
    pub(super) fn keep(&mut self, threads: usize, rows: MappedRows) -> u64 {
        let read = self.in_flight.keep(threads);
        let mapped = match rows {
            MappedRows::Keep => None,
            MappedRows::GiveBack => self.cache.take(),
        };
        read + mapped.map_or(0, |(_, held)| held.bytes())
    }

    fn send(&self, rows: &Mapped<T>, counts: &mut BlockCounts, mut f: impl FnMut(u32, T)) {
        for &(pair, payload) in rows {
            let (u, v) = (high(pair), low(pair));
            if u == v {
                match self.graph.self_loops {
                    SelfLoops::Keep => f(u, T::new(u, payload)),
                    SelfLoops::Drop => counts.dropped_loops += 1,
                }
            } else {
                f(u, T::new(v, payload));
                if !self.graph.directed {
                    f(v, T::new(u, payload));
                }
            }
        }
    }

    /// The rows of `edges`, whose first row is at position `at`, whose two keys are in
    /// the dictionary.
    fn map(
        &self,
        edges: &Edges<'_>,
        at: u64,
        looked_up: &mut LookedUp,
    ) -> Result<Mapped<T>, BuildError> {
        // Reserved with the piece (`batch_bytes`), or as the mapped rows when kept.
        let mut rows = buffer(&self.in_flight.memory, edges.len(), self.in_flight.name)?;
        if let Sets::Rows(_) = self.sets {
            let mut of_rows = self.sets.of_rows(edges);
            // The end of the row before, and its node: in sorted rows, that of the next one too.
            let mut last = [None; 2];
            for row in 0..edges.len() {
                let of_row = of_rows.of(row)?;
                let mut nodes = [None; 2];
                for (end, keys) in edges.ends().into_iter().enumerate() {
                    let named = (of_row[end], keys.key(row));
                    nodes[end] = match last[end] {
                        Some((before, node)) if before == named => node,
                        _ => self.dictionary[named.0].node_of_member(named.1)?,
                    };
                    last[end] = Some((named, nodes[end]));
                }
                if let [Some(u), Some(v)] = nodes {
                    let pair = u64::from(u) << 32 | u64::from(v);
                    rows.push((pair, T::payload(edges, row, at + widen(row))));
                }
            }
            return Ok(rows);
        }
        // The first and the last are the only one, or the two of the ends.
        let [sources, targets] = [
            &self.dictionary[0],
            &self.dictionary[self.dictionary.len() - 1],
        ];
        map_rows(
            edges,
            looked_up,
            #[inline(always)]
            |end, key| if end == 0 { sources } else { targets }.node_of_member(key),
            #[inline(always)]
            |row, u, v| {
                let pair = u64::from(u) << 32 | u64::from(v);
                rows.push((pair, T::payload(edges, row, at + widen(row))));
            },
        )?;
        Ok(rows)
    }
}

/// Calls `each` with every row of `edges` whose two keys have a node, and these: `node` gives
/// that of a key of the source (0) or of the target (1). A value of a dictionary is looked up once
/// in a block, and what was found is in `looked_up`.
#[inline]
fn map_rows(
    edges: &Edges<'_>,
    looked_up: &mut LookedUp,
    mut node: impl FnMut(usize, Key<'_>) -> Result<Option<u32>, DictionaryError>,
    mut each: impl FnMut(usize, u32, u32),
) -> Result<(), DictionaryError> {
    let coded = [edges.source, edges.target].map(Keys::coded);
    if coded.iter().all(Option::is_none) {
        // The source before, and its node: in rows sorted by source, that of the next one too.
        let mut last = None;
        return edges.source.rows(
            edges.target,
            #[inline(always)]
            |row, source, target| {
                let u = match last {
                    Some((key, id)) if key == source => id,
                    _ => node(0, source)?,
                };
                last = Some((source, u));
                if let (Some(u), Some(v)) = (u, node(1, target)?) {
                    each(row, u, v);
                }
                Ok(())
            },
        );
    }
    looked_up.meet(edges);
    let mut last = [None; 2];
    for row in 0..edges.len() {
        let mut ends = [None; 2];
        for column in 0..2 {
            ends[column] = if let Some((values, codes)) = coded[column] {
                let code = usize_of(codes[row]);
                let found = &mut looked_up.0[column][code];
                if *found == 0 {
                    *found = node(column, values.key(code))?.map_or(1, |node| u64::from(node) + 2);
                }
                found.checked_sub(2).map(low)
            } else {
                let key = if column == 0 {
                    edges.source
                } else {
                    edges.target
                }
                .key(row);
                match last[column] {
                    Some((before, node)) if before == key => node,
                    _ => {
                        let node = node(column, key)?;
                        last[column] = Some((key, node));
                        node
                    }
                }
            };
        }
        if let [Some(u), Some(v)] = ends {
            each(row, u, v);
        }
    }
    Ok(())
}

/// Where the items of an adjacency come from: blocks that a pass reads in parallel, as
/// often as the passes need, each sending the same items in the same order every time.
pub(super) trait Items<T>: Sync {
    /// Number of blocks.
    fn blocks(&self) -> usize;

    /// Calls `f(source, item)` for every item of block `block`, in order.
    fn items(&self, block: usize, f: impl FnMut(u32, T)) -> Result<BlockCounts, BuildError>;

    /// Bytes reserved for the reads, given back when the source is dropped.
    fn held(&self) -> u64;
}

impl<E: EdgeTable, D: ByteSource + Sync, T: FromRow> Items<T> for Rows<'_, '_, E, D, T> {
    fn blocks(&self) -> usize {
        self.fingerprints.blocks()
    }

    fn held(&self) -> u64 {
        let cache = self.cache.as_ref().map_or(0, |(_, held)| held.bytes());
        self.in_flight.held() + cache
    }

    /// One item per loop row kept, one per other row on a directed graph, and one in
    /// each direction on an undirected one, in input order.
    fn items(&self, block: usize, mut f: impl FnMut(u32, T)) -> Result<BlockCounts, BuildError> {
        super::go_on(self.progress)?;
        let mut counts = BlockCounts::default();
        if block < self.table.node_blocks() {
            return Ok(counts);
        }
        let cached = self.cache.as_ref().map(|(blocks, _)| &blocks[block]);
        if let Some(pieces) = cached.and_then(OnceLock::get) {
            for rows in pieces {
                super::go_on(self.progress)?;
                self.send(rows, &mut counts, &mut f);
            }
            return Ok(counts);
        }
        let mut lent = self.in_flight.take()?;
        let (buffers, looked_up) = lent.parts();
        let mut digest = Digest::default();
        let mut kept = Vec::new();
        let mut at = self.table.first_row(block);
        (self.table).read_block(block, buffers, Say::Nothing, |edges| {
            super::go_on(self.progress)?;
            digest.add(&edges);
            let rows = self.map(&edges, at, looked_up)?;
            let read = widen(edges.len());
            at += read;
            counts.rows += read;
            counts.rejected += read - widen(rows.len());
            // Identifiers that do not fit their kind were refused after the first pass,
            // so under `Refuse` a row left out here was not there then.
            if counts.rejected > 0 && self.on_invalid == OnInvalid::Refuse {
                return Err(BuildError::InputChanged);
            }
            self.send(&rows, &mut counts, &mut f);
            if cached.is_some() {
                // One place for the first piece, so that the list holds at most three
                // places a piece at any time (`PIECE_PLACES`).
                if kept.is_empty() {
                    kept.reserve_exact(1);
                }
                kept.push(rows);
            }
            Ok(())
        })?;
        if !self.fingerprints.check(block, digest) {
            return Err(BuildError::InputChanged);
        }
        if let Some(slot) = cached {
            let _ = slot.set(kept);
        }
        Ok(counts)
    }
}

pub(super) fn high(x: u64) -> u32 {
    u32::try_from(x >> 32).expect("32 bits")
}

pub(super) fn low(x: u64) -> u32 {
    u32::try_from(x & u64::from(u32::MAX)).expect("32 bits")
}

/// Runs `f` on every block, in parallel, and adds up what it counted; the first error
/// in block order is returned. It keeps nothing for each block: an input may have as many as rows.
pub(super) fn each_block(
    blocks: usize,
    f: impl Fn(usize) -> Result<BlockCounts, BuildError> + Send + Sync,
) -> Result<BlockCounts, BuildError> {
    let done = Mutex::new((BlockCounts::default(), None::<(usize, BuildError)>));
    par::for_each_range(blocks, ONE, |range| {
        let block = range.start;
        let counted = f(block);
        let (sum, failed) = &mut *lock(&done);
        match counted {
            Ok(counts) => sum.add(counts),
            Err(e) if failed.as_ref().is_none_or(|&(first, _)| block < first) => {
                *failed = Some((block, e));
            }
            Err(_) => {}
        }
    });
    let (sum, failed) = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    failed.map_or(Ok(sum), |(_, e)| Err(e))
}

/// What the counts of a directed graph keep of the nodes items end at
/// ([`ItemCounts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ends {
    /// Nothing: the graph is undirected.
    None,
    /// Whether each node is the target of an item, for the isolates.
    Marked,
    /// The items that end at each node: the length of its in-list when the in-adjacency
    /// follows and every event is kept, so that the out cut plans the in pass too.
    Counted,
}

impl Ends {
    /// What a build of a graph, directed or not, keeps: with the in-adjacency
    /// (`in_adjacency`) and every event kept (`events`), the items that end at each node.
    pub(super) fn of(directed: bool, in_adjacency: bool, events: bool) -> Self {
        match (directed, in_adjacency && events) {
            (false, _) => Self::None,
            (true, false) => Self::Marked,
            (true, true) => Self::Counted,
        }
    }
}

/// The number of items of each node, its list's length before pairs are merged, and
/// on a directed graph what [`Ends`] keeps of the items that end at it.
pub(super) struct ItemCounts {
    counts: NodeArray<AtomicU32>,
    targets: NodeArray<AtomicU64>,
    into: NodeArray<AtomicU32>,
    overflow: AtomicBool,
}

impl ItemCounts {
    /// Bytes of the counts of `nodes` nodes: a count each, and what `ends` keeps, a bit
    /// or a count each.
    pub(super) fn bytes_for(nodes: u64, ends: Ends) -> u64 {
        let ends = match ends {
            Ends::None => 0,
            Ends::Marked => nodes.div_ceil(64) * 8,
            Ends::Counted => nodes.saturating_mul(4),
        };
        nodes.saturating_mul(4).saturating_add(ends)
    }

    pub(super) fn new(memory: &Memory, nodes: u32, ends: Ends) -> Result<Self, MemoryError> {
        let n = usize_of(nodes);
        let (words, into) = match ends {
            Ends::None => (0, 0),
            Ends::Marked => (n.div_ceil(64), 0),
            Ends::Counted => (0, n),
        };
        // The arrays, checked before any is made: a refusal names their sum.
        let bytes = Self::bytes_for(u64::from(nodes), ends);
        let available = memory.available();
        if bytes > available {
            return Err(MemoryError::Budget(InsufficientBudget::new(
                "item counts",
                bytes,
                available,
            )));
        }
        Ok(Self {
            counts: NodeArray::try_from_fn(memory, "item counts", n, |_| AtomicU32::new(0))?,
            targets: NodeArray::try_from_fn(memory, "item targets", words, |_| AtomicU64::new(0))?,
            into: NodeArray::try_from_fn(memory, "item targets", into, |_| AtomicU32::new(0))?,
            overflow: AtomicBool::new(false),
        })
    }

    pub(super) fn add(&self, v: u32) {
        Self::count(&self.counts, v, &self.overflow);
    }

    fn count(counts: &NodeArray<AtomicU32>, v: u32, overflow: &AtomicBool) {
        let v = usize_of(v);
        if counts[v].fetch_add(1, Ordering::Relaxed) == u32::MAX {
            overflow.store(true, Ordering::Relaxed);
        }
    }

    /// Bytes held.
    pub(super) fn bytes(&self) -> u64 {
        self.counts.reserved_bytes() + self.targets.reserved_bytes() + self.into.reserved_bytes()
    }

    /// `v` is the target of an item (directed graphs only).
    pub(super) fn target(&self, v: u32) {
        if self.into.is_empty() {
            let v = usize_of(v);
            self.targets[v / 64].fetch_or(1 << (v % 64), Ordering::Relaxed);
        } else {
            Self::count(&self.into, v, &self.overflow);
        }
    }

    /// Nodes that no item starts or, on a directed graph, ends at.
    pub(super) fn isolates(&self) -> u64 {
        let mut isolates = 0;
        for (v, c) in self.counts.iter().enumerate() {
            let target = self
                .targets
                .get(v / 64)
                .is_some_and(|w| w.load(Ordering::Relaxed) >> (v % 64) & 1 == 1)
                || self
                    .into
                    .get(v)
                    .is_some_and(|c| c.load(Ordering::Relaxed) > 0);
            isolates += u64::from(c.load(Ordering::Relaxed) == 0 && !target);
        }
        isolates
    }

    /// The items of each node alone: what is kept of the nodes they end at is given back.
    pub(super) fn into_items(self) -> NodeArray<AtomicU32> {
        self.counts
    }

    /// # Errors
    ///
    /// [`BuildError::LongList`] when a node has 2^32 items or more, or 2^32 items end at
    /// it, of at most `most`.
    pub(super) fn checked(self, most: u64) -> Result<Self, BuildError> {
        if self.overflow.load(Ordering::Relaxed) {
            let items = 1 << 32;
            return Err(BuildError::LongList { items, most });
        }
        Ok(self)
    }

    /// The items of each node.
    pub(super) fn lengths(&self) -> Lengths<'_> {
        Lengths::Counted(&self.counts)
    }

    /// The items that end at each node, when they are counted ([`Ends::Counted`]).
    pub(super) fn in_lengths(&self) -> Option<Lengths<'_>> {
        (!self.into.is_empty()).then_some(Lengths::Counted(&self.into))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, MemorySource};

    use super::*;
    use crate::table::Passed;
    use crate::text::{TextOptions, TextReader};

    /// A key that is coded by a dictionary is looked up once in a block, whatever its batches,
    /// also where the keys of the other column are not coded, and a key of no node too; and the
    /// rows are those of the same keys not coded. It fails when what is found is not kept from
    /// batch to batch.
    #[test]
    fn a_value_of_a_dictionary_is_looked_up_once() {
        let values = Keys::UInt(&[10, 11, 12, 13]);
        let (codes, others) = ([0, 2, 2, 1, 0, 2, 3, 0], [12, 12, 10, 13, 10, 10, 12, 11]);
        let keys = codes.map(|code| match values.key(usize_of(code)) {
            Key::UInt(key) => key,
            _ => unreachable!("they are integers"),
        });
        let mapped = |coded: bool, turned: bool| {
            let (mut rows, mut looked) = (Vec::new(), Vec::new());
            let mut looked_up = LookedUp::default();
            for batch in [0..3, 3..8] {
                let ends = if coded {
                    let codes = &codes[batch.clone()];
                    let values = &values;
                    Keys::Coded { values, codes }
                } else {
                    Keys::UInt(&keys[batch.clone()])
                };
                let mut ends = [ends, Keys::UInt(&others[batch.clone()])];
                if turned {
                    ends.reverse();
                }
                let edges = Edges {
                    source: ends[0],
                    target: ends[1],
                    weight: None,
                    time: None,
                    types: None,
                    passed: Passed::default(),
                };
                let node = |_, key: Key<'_>| {
                    let Key::UInt(key) = key else {
                        unreachable!("they are integers")
                    };
                    looked.push(key);
                    Ok((key != 11).then(|| u32::try_from(key).unwrap()))
                };
                let each = |row, u, v| rows.push((batch.start + row, u, v));
                map_rows(&edges, &mut looked_up, node, each).unwrap();
            }
            (rows, looked)
        };
        for turned in [false, true] {
            let (rows, looked) = mapped(true, turned);
            assert_eq!(rows, mapped(false, turned).0);
            assert_eq!(rows.len(), 6);
            // Those of the dictionary, and the six runs of the other column, which a batch ends.
            let mut count = [0; 4];
            looked
                .iter()
                .for_each(|&key| count[usize::try_from(key - 10).unwrap()] += 1);
            assert_eq!(count, [1 + 2, 1 + 1, 1 + 2, 1 + 1], "{looked:?}");
        }
    }

    /// The digests of more blocks than a piece of their file holds are read as they were kept; a
    /// file with a part of one, or with that of a block never read, is of another input. The source
    /// of truth is each digest, by its block. It fails when a piece is read from the place of
    /// another.
    #[cfg(feature = "native")]
    #[test]
    fn digests_are_read_as_they_are_kept() {
        let digests: Vec<u64> = (1..=1_300_u64)
            .map(|block| block.wrapping_mul(0x9e37_79b9_7f4a_7c15))
            .collect();
        let mut bytes: Vec<u8> = digests.iter().flat_map(|d| d.to_le_bytes()).collect();
        let memory = Memory::unlimited();
        let held = Stage::open(memory.clone());
        let kept = Fingerprints::new(&held, digests.len(), None).unwrap();
        for (kept, &digest) in kept.digests.iter().zip(&digests) {
            kept.store(digest, Ordering::Relaxed);
        }
        let mut written = vec![0; bytes.len()];
        for (piece, written) in written.chunks_mut(1_001).enumerate() {
            kept.read_at(widen(piece) * 1_001, written).unwrap();
        }
        assert!(written == bytes);
        assert!(kept.read_at(kept.len() - 3, &mut [0; 4]).is_err());

        let read = |bytes: &[u8]| Fingerprints::read(&held, &MemorySource::new(bytes), None);
        let again = read(&bytes).unwrap();
        let again = again.digests.iter().map(|d| d.load(Ordering::Relaxed));
        assert!(again.eq(digests));
        let changed = |bytes: &[u8]| matches!(read(bytes), Err(BuildError::InputChanged));
        assert!(changed(&bytes[1..]));
        bytes[8 * 700..][..8].fill(0);
        assert!(changed(&bytes));
    }

    /// Of the blocks that fail, the error is that of the first in their order, on one thread and on
    /// more; where none does, the counts are those of all. It fails when the error is that of the
    /// block that ends first, or last.
    #[test]
    fn the_first_block_that_fails_gives_the_error() {
        let failed = [70_usize, 31, 90];
        let run = |threads: usize, failed: &[usize]| {
            let block = |block: usize| {
                if failed.contains(&block) {
                    let refused = InsufficientBudget::new("a block", widen(block), 0);
                    return Err(BuildError::Budget(refused));
                }
                Ok(BlockCounts {
                    rows: widen(block),
                    rejected: 2,
                    dropped_loops: 1,
                })
            };
            let threads = NonZeroUsize::new(threads).unwrap();
            par::with_threads(threads, || each_block(100, block)).unwrap()
        };
        for threads in [1, 4] {
            let counts = run(threads, &[]).unwrap();
            let counts = [counts.rows, counts.rejected, counts.dropped_loops];
            assert_eq!(counts, [4_950, 200, 100]);
            let error = run(threads, &failed).unwrap_err();
            assert!(
                matches!(&error, BuildError::Budget(e) if e.needed == 31),
                "{error:?}"
            );
        }
    }

    /// What the blocks in flight reserve is reserved once, before any is made, and given
    /// back on every path: a set given back, one more made for a thread that holds one,
    /// that one refused, a thread that waits for a set given back, and the end of the
    /// pass.
    #[test]
    fn blocks_in_flight_give_back_what_they_reserve() {
        let text = b"1\t2\n3\t4\n".repeat(100);
        let reader =
            TextReader::open_with_chunk(MemorySource::new(&text[..]), &TextOptions::default(), 64)
                .unwrap();
        let blocks = EdgeTable::blocks(&reader).unwrap();
        assert!(blocks > 2);
        let per = reader.block_sizes().memory + 10;
        let refused = Memory::from(Arc::new(Budget::new(2 * per - 1)));
        assert!(
            InFlight::new(&reader, &refused, 2, blocks, 10)
                .fill()
                .is_err()
        );
        assert_eq!(refused.available(), 2 * per - 1);
        // A pass over fewer blocks than threads makes one set per block.
        let budget = Arc::new(Budget::new(3 * per));
        let memory = Memory::from(Arc::clone(&budget));
        let few = InFlight::new(&reader, &memory, 8, 2, 10);
        few.fill().unwrap();
        assert_eq!(budget.used(), 2 * per);
        drop(few);
        assert_eq!(budget.used(), 0);

        // None made: a thread makes one rather than wait, and it is given back between
        // passes; a second fill makes only what is missing.
        let in_flight = InFlight::new(&reader, &memory, 2, blocks, 10);
        drop(in_flight.take().unwrap());
        assert_eq!(budget.used(), per);
        in_flight.fill().unwrap();
        assert_eq!(budget.used(), 2 * per);
        in_flight.give_back();
        assert_eq!(budget.used(), 0);
        in_flight.fill().unwrap();
        in_flight.fill().unwrap();
        assert_eq!(budget.used(), 2 * per);
        let a = in_flight.take().unwrap();
        let b = in_flight.take().unwrap();
        // This thread holds sets: one more, from the budget.
        let c = in_flight.take().unwrap();
        assert_eq!(budget.used(), 3 * per);
        assert!(in_flight.take().is_err());
        assert_eq!(budget.used(), 3 * per);
        drop((a, b, c));
        assert_eq!(budget.used(), 3 * per);
        // Another thread waits for a set given back, and makes none.
        let held: Vec<_> = (0..3).map(|_| in_flight.take().unwrap()).collect();
        std::thread::scope(|s| {
            let other = s.spawn(|| {
                let mut lent = in_flight.take().unwrap();
                let (buffers, _) = lent.parts();
                let pieces = reader.read_block_into(0, buffers).unwrap();
                pieces.tally().rows()
            });
            // It cannot go on while every set is held.
            std::thread::sleep(std::time::Duration::from_millis(20));
            assert!(!other.is_finished());
            drop(held);
            assert!(other.join().unwrap() > 0);
        });
        assert_eq!(budget.used(), 3 * per);
        drop(in_flight);
        assert_eq!(budget.used(), 0);
    }
}
