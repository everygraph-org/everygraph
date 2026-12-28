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
use super::layout::{self, Lengths};
use super::needs::{Identifiers, Known, MappedRows, TALLIES, tallies_bytes};
use super::{BuildError, BuildPhase, GraphOptions, ONE, Progress, SelfLoops, buffer};
use crate::ids::{
    Batches, Buf, Collected, Dictionary, DictionaryError, IdColumnType, Key, KeyKind, KeySource,
};
use crate::text::{
    Batch, BlockBuffers, HEADER, OnInvalid, ReaderBytes, SCRATCH_IN_MEMORY, Summary, Tallies,
    TextError, TextReader,
};

/// The input as the dictionary reads it: the source and target keys of every row, in
/// input order. The position of a key is `(block << 32) | (2 * row + column)`, which
/// increases along the input because a block of 4 MiB holds fewer than 2^31 rows. It
/// keeps each block's tally, reserved for the whole first pass, and fingerprint, and
/// reports the first full read as the `reading` phase.
pub(super) struct TextKeys<'r, S> {
    reader: &'r TextReader<S>,
    in_flight: &'r InFlight<'r, S>,
    blocks: usize,
    fingerprints: &'r Fingerprints,
    tallies: Mutex<(Tallies, Reservation)>,
    first_reads: AtomicUsize,
    rows: AtomicU64,
    /// The rows from an identifier to itself.
    loops: AtomicU64,
    /// The threads the build goes on with.
    threads: AtomicUsize,
    /// The kind that both identifiers of a row must fit, once some were found not to.
    kind: OnceLock<KeyKind>,
    progress: &'r dyn Progress,
}

impl<'r, S: ByteSource + Sync> TextKeys<'r, S> {
    pub(super) fn new(
        in_flight: &'r InFlight<'r, S>,
        fingerprints: &'r Fingerprints,
        threads: NonZeroUsize,
        progress: &'r dyn Progress,
    ) -> Result<Self, MemoryError> {
        let blocks = fingerprints.blocks();
        let reader = in_flight.reader;
        let bytes = Self::tallies_on(threads, reader, blocks);
        let reserved = in_flight
            .memory
            .reserve(TALLIES, MemoryKind::Anonymous, bytes)?;
        Ok(Self {
            reader,
            in_flight,
            blocks,
            fingerprints,
            tallies: Mutex::new((reader.tallies(blocks), reserved)),
            first_reads: AtomicUsize::new(0),
            rows: AtomicU64::new(0),
            loops: AtomicU64::new(0),
            threads: AtomicUsize::new(threads.get()),
            kind: OnceLock::new(),
            progress,
        })
    }

    /// Gives no more the rows with an identifier that does not fit `kind`: such a row is not
    /// read, its other identifier is no node for it, and nothing is remarked of it.
    pub(super) fn only(&self, kind: KeyKind) {
        let _ = self.kind.set(kind);
    }

    /// What the tallies of `blocks` blocks of `reader` hold while `threads` threads read.
    fn tallies_on(threads: NonZeroUsize, reader: &TextReader<S>, blocks: usize) -> u64 {
        tallies_bytes(
            widen(blocks),
            widen(threads.get().min(blocks)),
            reader.tally_bytes(),
            reader.problems_bytes(),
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
        let bytes = Self::tallies_on(threads, self.reader, self.blocks);
        let (_, held) = &mut *lock(&self.tallies);
        held.shrink(held.bytes().saturating_sub(bytes));
    }

    /// The rows from an identifier to itself.
    pub(super) fn loops(&self) -> u64 {
        self.loops.load(Ordering::Relaxed)
    }

    /// What the tallies of every block add up to.
    pub(super) fn summarize(self) -> Result<Summary, TextError> {
        let (tallies, _held) = self
            .tallies
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        self.reader.summarize(tallies.into_tallies())
    }
}

impl<S: ByteSource + Sync> KeySource for TextKeys<'_, S> {
    fn column(&self) -> IdColumnType {
        self.reader.layout().ids.column()
    }

    fn chunks(&self) -> usize {
        self.blocks
    }

    fn threads(&self) -> Option<NonZeroUsize> {
        Some(Self::threads(self))
    }

    fn fewer_threads(&self, threads: NonZeroUsize) -> bool {
        let fewer = self.progress.fewer_threads(threads);
        if fewer {
            self.go_on_with(threads);
        }
        fewer
    }

    fn begin(&self) -> Result<(), DictionaryError> {
        Ok(self.in_flight.fill()?)
    }

    fn end(&self) {
        self.in_flight.give_back();
    }

    fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
        let read = Identifiers {
            keys: Known::Collected(*keys),
            blocks: widen(self.blocks),
            rows: self.rows.load(Ordering::Relaxed),
            loops: Self::loops(self),
            rounding: self.in_flight.memory.pages().rounding(),
            available: self.in_flight.memory.available(),
            threads: Self::threads(self),
        };
        self.go_on_with(self.progress.identifiers(&read)?);
        Ok(())
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        if self.progress.stopped() {
            return Err(DictionaryError::Input(Box::new(Stop)));
        }
        let changed = || DictionaryError::Input(Box::new(Changed));
        let kind = self.kind.get().copied();
        let mut buffers = self.in_flight.take()?;
        let mut pieces = self
            .reader
            .read_block_into(chunk, &mut buffers)
            .map_err(|e| {
                if truncated(&e) {
                    changed()
                } else {
                    DictionaryError::Input(Box::new(e))
                }
            })?
            .remark_only(kind);
        let mut digest = Digest::default();
        let mut at = widen(chunk) << 32;
        let mut loops = 0;
        let column = self.column();
        while let Some(batch) = pieces.next() {
            loops += digest.add(batch);
            let columns = [batch.source.keys(), batch.target.keys()];
            // The rows that fit, in runs: all of them, but for a kind that some do not.
            let misfit = |kind: KeyKind, rows: Range<usize>| {
                let fits = |row| (columns.iter()).all(|keys| kind.accepts(column, keys.key(row)));
                rows.into_iter().find(|&row| !fits(row))
            };
            let mut first = 0;
            while first < batch.len() {
                let end = kind.and_then(|kind| misfit(kind, first..batch.len()));
                let end = end.unwrap_or(batch.len());
                if first < end {
                    let position = at + 2 * widen(first);
                    f(position, &columns.map(|keys| keys.of(first..end)))?;
                }
                first = end + 1;
            }
            at += 2 * widen(batch.len());
        }
        let tally = pieces.tally();
        if !self.fingerprints.check(chunk, digest) {
            return Err(changed());
        }
        let rows = tally.rows();
        let first = lock(&self.tallies).0.record(chunk, tally);
        if first {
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

/// What a read reports when the input changed under it; `BuildError::InputChanged`.
#[derive(Debug)]
pub(super) struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the input changed while it was read")
    }
}

impl std::error::Error for Changed {}

/// What a read reports when the caller asked to stop; `BuildError::Stopped`.
#[derive(Debug)]
pub(crate) struct Stop;

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stopped at the caller's request")
    }
}

impl std::error::Error for Stop {}

/// Whether a read failed because the source is now shorter than when it was opened.
fn truncated(e: &TextError) -> bool {
    let TextError::Read(ReadError::Backend(cause)) = e else {
        return matches!(e, TextError::Read(ReadError::OutOfBounds { .. }));
    };
    cause
        .downcast_ref::<std::io::Error>()
        .is_some_and(|io| io.kind() == std::io::ErrorKind::UnexpectedEof)
}

/// A digest of each block's identifiers, taken the first time the block is read and
/// compared every later time: a block that changed between passes would send other
/// items, and a key that is not in the dictionary maps to some other node's id.
/// Beside them, what the reader of the input holds for as long, since every pass reads it.
pub(super) struct Fingerprints {
    digests: NodeArray<AtomicU64>,
    header: Reservation,
    scratch: Option<Reservation>,
}

/// What [`Fingerprints`] reserve.
const DIGESTS: &str = "block digests";

impl Fingerprints {
    /// Of `blocks` blocks, none read yet, of an input whose reader holds `reader`.
    pub(super) fn new(
        memory: &Memory,
        blocks: usize,
        reader: ReaderBytes,
    ) -> Result<Self, MemoryError> {
        Self::of(memory, blocks, reader, |_| 0)
    }

    fn of(
        memory: &Memory,
        blocks: usize,
        reader: ReaderBytes,
        digest: impl Fn(usize) -> u64 + Sync,
    ) -> Result<Self, MemoryError> {
        Ok(Self {
            header: memory.reserve(HEADER, MemoryKind::Anonymous, reader.header)?,
            scratch: (reader.scratch)
                .map(|b| memory.reserve(SCRATCH_IN_MEMORY, MemoryKind::Anonymous, b))
                .transpose()?,
            digests: NodeArray::try_from_fn(memory, DIGESTS, blocks, |b| {
                AtomicU64::new(digest(b))
            })?,
        })
    }

    pub(super) fn blocks(&self) -> usize {
        self.digests.len()
    }

    /// Bytes they reserve.
    pub(super) fn reserved_bytes(&self) -> u64 {
        self.digests.reserved_bytes() + self.header.bytes() + self.scratch().unwrap_or(0)
    }

    /// Of these bytes, those of the scratch where that is held in memory.
    pub(super) fn scratch(&self) -> Option<u64> {
        self.scratch.as_ref().map(Reservation::bytes)
    }

    /// The digests, 8 bytes each, little-endian.
    pub(super) fn to_le_bytes(&self) -> Vec<u8> {
        self.digests
            .iter()
            .flat_map(|d| d.load(Ordering::Relaxed).to_le_bytes())
            .collect()
    }

    /// The digests that [`to_le_bytes`](Self::to_le_bytes) wrote, in `memory`, as
    /// [`new`](Self::new).
    ///
    /// # Errors
    ///
    /// [`BuildError::InputChanged`] unless `bytes` holds a whole number of digests, none
    /// of them 0 (a block never read); [`BuildError::Budget`] if they do not fit.
    #[cfg(feature = "native")]
    pub(super) fn from_le_bytes(
        memory: &Memory,
        bytes: &[u8],
        reader: ReaderBytes,
    ) -> Result<Self, BuildError> {
        let (digests, rest) = bytes.as_chunks::<8>();
        let digest = |d: &[u8; 8]| u64::from_le_bytes(*d);
        if !rest.is_empty() || digests.iter().any(|d| digest(d) == 0) {
            return Err(BuildError::InputChanged);
        }
        Ok(Self::of(memory, digests.len(), reader, |b| {
            digest(&digests[b])
        })?)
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

/// The digest of a block's identifiers, taken row by row, so that it does not depend
/// on how the block was cut into pieces.
#[derive(Default)]
struct Digest {
    state: u64,
    rows: u64,
}

impl Digest {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;

    /// Adds the rows of `batch`, and returns those from an identifier to itself.
    fn add(&mut self, batch: &Batch) -> u64 {
        let id = |key: Key<'_>| match key {
            Key::UInt(id) => id,
            Key::Int(id) => u64::from_ne_bytes(id.to_ne_bytes()),
            Key::Bytes(id) => xxh3_64(id),
        };
        let mut loops = 0;
        let Ok(()) = (batch.source.keys()).rows(batch.target.keys(), |_, source, target| {
            self.mix(id(source));
            self.mix(id(target));
            loops += u64::from(source == target);
            Ok::<_, Infallible>(())
        });
        self.rows += widen(batch.len());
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

/// The rows of the input as pairs of node ids, with what their items carry (`T`),
/// block by block.
pub(super) struct Rows<'a, 'd, S, D, T: FromRow> {
    reader: &'a TextReader<S>,
    dictionary: &'a Dictionary<'d, D>,
    graph: GraphOptions,
    fingerprints: &'a Fingerprints,
    progress: &'a dyn Progress,
    in_flight: InFlight<'a, S>,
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
    let rounded = pieces.min(cache / rounding.from.max(1));
    let bytes = cache
        .saturating_add(rounding.most(rounded))
        .saturating_add(pieces.saturating_mul(PIECE_PLACES))
        .saturating_add(blocks.saturating_mul(PLACE));
    (bytes <= available / 8).then_some(bytes)
}

/// Bytes the mapped rows of a piece of `reader` hold.
pub(super) fn piece_bytes<S: ByteSource + Sync, T: FromRow>(reader: &TextReader<S>) -> u64 {
    widen(reader.piece_rows()).saturating_mul(cache_bytes_per_row::<T>())
}

/// The blocks a pass reads at once, each in buffers of its own (`TextReader::block_buffers`),
/// reserved as "text blocks in flight" before the pass begins: one set per thread of the
/// build, made when the pass begins ([`fill`](Self::fill)), and kept from block to
/// block until it ends ([`give_back`](Self::give_back), or the end of the `InFlight`). A
/// thread that finds none idle waits for one, so a larger pool reads no more blocks at
/// once; but a thread that already holds a set (a nested parallel loop), or finds none
/// made, gets one more, if the budget holds it, as it would otherwise wait for ever.
pub(super) struct InFlight<'r, S> {
    reader: &'r TextReader<S>,
    memory: Memory,
    /// Bytes reserved for each block.
    bytes: u64,
    /// Of [`bytes`](Self::bytes), those from the budget's pages: the text and the rows a
    /// piece maps to.
    pages: u64,
    pool: Mutex<Pool>,
    returned: Condvar,
}

/// The sets of an [`InFlight`] not lent, how many exist, and how many
/// [`fill`](InFlight::fill) makes.
struct Pool {
    idle: Vec<(BlockBuffers, Reservation)>,
    made: usize,
    sets: usize,
}

std::thread_local! {
    /// The [`InFlight`]s (by address) whose buffers this thread holds.
    static HOLDING: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What [`InFlight`] reserves.
const IN_FLIGHT: &str = "text blocks in flight";

impl<'r, S: ByteSource + Sync> InFlight<'r, S> {
    /// The buffers of `threads` blocks of `reader` (fewer if it has fewer blocks), with
    /// `piece_bytes` more for each, in `memory`, none made yet.
    pub(super) fn new(
        reader: &'r TextReader<S>,
        memory: &Memory,
        threads: usize,
        blocks: usize,
        piece_bytes: u64,
    ) -> Self {
        let sets = threads.min(blocks);
        // Each buffer from the pages holds whole pages.
        let rounding = memory.pages().rounding().most(2);
        Self {
            reader,
            memory: memory.clone(),
            bytes: reader.block_memory() + piece_bytes + rounding,
            pages: widen(reader.text_bytes()) + piece_bytes + rounding,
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
            return Err(InsufficientBudget::new(IN_FLIGHT, all, available));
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

    fn make(&self) -> Result<(BlockBuffers, Reservation), InsufficientBudget> {
        let reservation = self
            .memory
            .reserve(IN_FLIGHT, MemoryKind::Anonymous, self.bytes)?;
        Ok((self.reader.block_buffers(self.memory.pages()), reservation))
    }

    /// Buffers for one block, given back when dropped: idle ones, or the next ones
    /// given back.
    fn take(&self) -> Result<Lent<'_, 'r, S>, InsufficientBudget> {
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
struct Lent<'i, 'r, S> {
    in_flight: &'i InFlight<'r, S>,
    held: Option<(BlockBuffers, Reservation)>,
}

impl<S> std::ops::Deref for Lent<'_, '_, S> {
    type Target = BlockBuffers;

    fn deref(&self) -> &BlockBuffers {
        &self.held.as_ref().expect("held until dropped").0
    }
}

impl<S> std::ops::DerefMut for Lent<'_, '_, S> {
    fn deref_mut(&mut self) -> &mut BlockBuffers {
        &mut self.held.as_mut().expect("held until dropped").0
    }
}

impl<S> Drop for Lent<'_, '_, S> {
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

impl<'a, 'd, S: ByteSource + Sync, D: ByteSource + Sync, T: FromRow> Rows<'a, 'd, S, D, T> {
    pub(super) fn new(
        input: &super::Input<'a, 'd, S, D>,
        graph: GraphOptions,
        progress: &'a dyn Progress,
        threads: usize,
        memory: &Memory,
        cache: Option<Cache>,
    ) -> Result<Self, MemoryError> {
        let super::Input {
            reader,
            dictionary,
            fingerprints,
            ..
        } = *input;
        let blocks = fingerprints.blocks();
        let in_flight = InFlight::new(reader, memory, threads, blocks, piece_bytes::<S, T>(reader));
        in_flight.fill()?;
        let kept = cache.and_then(|c| {
            // A map of its own per piece, in whole pages: a piece holds 32 Ki rows
            // (512 KiB), and the cache at most an eighth of the budget, so the maps
            // stay below `vm.max_map_count` up to a budget of about 256 GB.
            let pieces = c.rows.div_ceil(widen(reader.piece_rows()))
                + widen(blocks).saturating_mul(widen(reader.block_pieces()));
            kept_bytes(
                c.rows.saturating_mul(cache_bytes_per_row::<T>()),
                pieces,
                widen(blocks),
                memory.pages().rounding(),
                memory.available().saturating_sub(c.counts),
            )
        });
        let cache = match kept {
            Some(bytes) => {
                let reservation = memory.reserve("mapped rows", MemoryKind::Anonymous, bytes)?;
                Some(((0..blocks).map(|_| OnceLock::new()).collect(), reservation))
            }
            None => None,
        };
        Ok(Self {
            reader,
            dictionary,
            graph,
            fingerprints,
            progress,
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

    /// The rows of `batch`, whose first row is at position `at`, whose two keys are in
    /// the dictionary.
    fn map(&self, batch: &Batch, at: u64) -> Result<Mapped<T>, BuildError> {
        // Reserved with the piece (`piece_bytes`), or as the mapped rows when kept.
        let mut rows = buffer(&self.in_flight.memory, batch.len(), IN_FLIGHT)?;
        // The source before, and its id: in rows sorted by source, that of the next one too.
        let mut last = None;
        (batch.source.keys()).rows(batch.target.keys(), |row, source, target| {
            let u = match last {
                Some((key, id)) if key == source => id,
                _ => self.dictionary.id_of_member(source)?,
            };
            last = Some((source, u));
            if let (Some(u), Some(v)) = (u, self.dictionary.id_of_member(target)?) {
                let pair = u64::from(u.get()) << 32 | u64::from(v.get());
                rows.push((pair, T::payload(batch, row, at + widen(row))));
            }
            Ok::<_, DictionaryError>(())
        })?;
        Ok(rows)
    }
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

impl<S: ByteSource + Sync, D: ByteSource + Sync, T: FromRow> Items<T> for Rows<'_, '_, S, D, T> {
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
        let cached = self.cache.as_ref().map(|(blocks, _)| &blocks[block]);
        if let Some(pieces) = cached.and_then(OnceLock::get) {
            for rows in pieces {
                self.send(rows, &mut counts, &mut f);
            }
            return Ok(counts);
        }
        let mut buffers = self.in_flight.take()?;
        let mut pieces = self
            .reader
            .read_block_into(block, &mut buffers)
            .map_err(|e| {
                if truncated(&e) {
                    BuildError::InputChanged
                } else {
                    e.into()
                }
            })?;
        let mut digest = Digest::default();
        let mut kept = Vec::new();
        let mut at = widen(block) << 32;
        while let Some(batch) = pieces.next() {
            digest.add(batch);
            let rows = self.map(batch, at)?;
            let read = widen(batch.len());
            at += read;
            counts.rows += read;
            counts.rejected += read - widen(rows.len());
            // Identifiers that do not fit their kind were refused after the first pass,
            // so under `Refuse` a row left out here was not there then.
            if counts.rejected > 0 && self.reader.on_invalid() == OnInvalid::Refuse {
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
        }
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
/// in block order is returned.
pub(super) fn each_block(
    blocks: usize,
    f: impl Fn(usize) -> Result<BlockCounts, BuildError> + Send + Sync,
) -> Result<BlockCounts, BuildError> {
    let results = par::map_ranges(blocks, ONE, |range| f(range.start));
    let mut total = BlockCounts::default();
    for result in results {
        let counts = result?;
        total.rows += counts.rows;
        total.rejected += counts.rejected;
        total.dropped_loops += counts.dropped_loops;
    }
    Ok(total)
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

    /// The counts in node order. They are wrong once [`checked`](Self::checked) fails.
    pub(super) fn values(&self) -> impl Iterator<Item = u32> + '_ {
        layout::values(&self.counts)
    }

    /// # Errors
    ///
    /// [`BuildError::TooLarge`] when a node has 2^32 items or more, or 2^32 items end at
    /// it.
    pub(super) fn checked(self) -> Result<Self, BuildError> {
        if self.overflow.load(Ordering::Relaxed) {
            return Err(BuildError::TooLarge("a node with 2^32 items or more"));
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
    use crate::text::TextOptions;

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
        let blocks = reader.blocks().unwrap().unwrap();
        assert!(blocks > 2);
        let per = reader.block_memory() + 10;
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
                let mut buffers = in_flight.take().unwrap();
                let pieces = reader.read_block_into(0, &mut buffers).unwrap();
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
