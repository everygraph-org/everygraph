// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Building a dictionary: the distinct-key pass with spilling, then three phases over
//! what it spilled. The phases are described in the module documentation ("How a
//! dictionary is built").
//!
//! The builder is byte-identical for the same input and options at any thread count
//! and budget; that is a property of this implementation (each step whose grouping
//! depends on threads or budget is followed by an ordering by key, hash or position),
//! not of the format, which a reader needs only to read.

mod collect;
mod needs;
mod phases;
mod runs;

use std::num::NonZeroUsize;
use std::sync::{Mutex, MutexGuard, PoisonError};

use everygraph_core::{ByteSource, InsufficientBudget, MemoryAccountant, par, widen};

use collect::collect;
pub use collect::{Collector, Worker};
pub use needs::Collected;
use needs::replanned;
pub(crate) use needs::{
    DENSE_BITS_PER_KEY, Sampled, Stored, Working, bitmap_least, bitmap_limit, dense_enough,
    hashed_in, hashed_least, hashed_resident, sections_least,
};
pub use phases::Distinct;

use super::dense::{DenseBits, PURPOSE as BITMAP};
use super::hash::{FINE, index};
use super::kind::{
    Detector, Forms, IdColumnType, Key, KeyKind, Keys, Lowercase, MAX_KEY_BYTES, check_stored,
    dense_index, int_code,
};
pub(super) use super::lengths::SKETCH_BYTES;
use super::scratch::{Reservation, Scratch, WRITE_BUFFER, filled};
use super::set::Set;
use super::{DictionaryError, IdOrder, too_many_nodes};

/// One key in 2^`SAMPLE_BITS` (by hash) is kept in the sample that sizes the phases.
const SAMPLE_BITS: u32 = 10;
/// The smallest table a worker can hold a key of [`MAX_KEY_BYTES`] in: 1,024 entries
/// (40 KiB), 2,048 slots (8 KiB) and a 64 KiB arena.
const TABLE_BASE: u64 = 112 << 10;
/// What a worker needs to spill its table: the write buffers of its runs and of their
/// sample, a run's index and one record.
const FLUSH_BYTES: u64 = (2 * WRITE_BUFFER + (FINE + 1) * 8 + MAX_KEY_BYTES + 64) as u64;
/// The bytes of a run's index: where each fine partition starts, where the last one ends,
/// and the index of the run before it.
const RUN_INDEX: u64 = ((FINE + 2) * 8) as u64;
/// The most bytes of the run of a table that [`TABLE_BASE`] holds, every key of it in the
/// sample too. Where the scratch is held in memory, each worker holds room for it from its
/// start to the end of the pass, so that it can always write one run.
const SMALLEST_RUN: u64 = 2 * (SMALLEST_KEYS * 28 + MAX_KEY_BYTES as u64) + RUN_INDEX;
/// The keys of that table, and the bytes of keys from which one that grows step by step
/// may be full: twice as many are made beside them, which the base does not hold.
const SMALLEST_KEYS: u64 = 1 << 10;
const SMALLEST_ARENA: u64 = 32 << 10;
/// Runs are read through a window of this size (at least one record), so that the
/// memory a reader holds does not depend on how the keys were spread over runs.
const READ_WINDOW: usize = 256 << 10;
/// Memory each worker holds for the whole pass, reserved as the worker is made: with it
/// a worker can always spill and go on, however the rest of the budget is shared out.
pub(super) const WORKER_BASE: u64 = TABLE_BASE + FLUSH_BYTES;
/// What a worker of the hashed form holds: its base and its sketch of the distinct keys.
const SKETCHED_BASE: u64 = WORKER_BASE + SKETCH_BYTES;
/// What a phase-C bucket holds beside its write buffer, at most: its spill writer, its
/// source, its splitter and its counts in the vectors of the passes.
pub(crate) const BUCKET_SMALL: usize = 512;
/// Most workers a collector makes.
const MAX_WORKERS: u64 = 1024;
/// What a worker of a bitmap keeps at the most: its state, twice while the pool's vector
/// grows, and the invalid keys it shows, 16 of 64 bytes of any text. It keeps no table.
pub(super) const BITMAP_WORKER: u64 = 6 << 10;
/// The workers of a bitmap whose keep the first one's base holds.
pub(super) const BITMAP_WORKERS: u64 = WORKER_BASE / BITMAP_WORKER;
/// What the distinct-key pass reserves.
const DISTINCT_KEYS: &str = "id dictionary distinct keys";
/// The purpose of what the hash function holds, and of the tasks that solve its parts:
/// each task's table of its unit's keys, their hashes by part, the solver's working
/// memory and the records for phase C. A task's reservation for what its parts hold
/// joins the hash function's, which needs one purpose.
pub(crate) const HASH_FUNCTION: &str = "id dictionary hash function";

/// How many workers a collector makes when `available` bytes of the budget are left:
/// one per 32 bases, 1 to 1,024. A function of the budget alone, not of the threads.
pub(crate) fn worker_cap(available: u64) -> u64 {
    (available / (32 * SKETCHED_BASE)).clamp(1, MAX_WORKERS)
}
/// A count of keys that follows their hashes (the sample, a part, a unit), whose mean is
/// `mean`: four standard deviations above it, and below it, the square root rounded up.
pub(super) fn above(mean: u64) -> u64 {
    mean + 4 * ceil_sqrt(mean) + 4
}

pub(super) fn below(mean: u64) -> u64 {
    mean.saturating_sub(4 * ceil_sqrt(mean) + 4)
}

/// The most the mean of a count that follows hashes is when `seen` were counted: the mean
/// `m` that `seen` is four standard deviations below, `m − 4 √m = seen`. A count of none
/// bounds its mean at 16, where [`above`] of a mean of 0 allows a count of 4.
pub(super) fn mean_at_most(seen: u64) -> u64 {
    seen + 4 * ceil_sqrt(seen + 4) + 8
}

pub(super) fn ceil_sqrt(x: u64) -> u64 {
    let r = x.isqrt();
    if r * r < x { r + 1 } else { r }
}

/// Invalid keys kept as examples (the ones at the smallest positions).
const MAX_EXAMPLES: usize = 16;
/// Hash seeds whose build may fail before [`DictionaryError::NoHashFunction`].
const MAX_SEEDS: u64 = 8;
/// Seeds whose sketch of the distinct keys may disagree with their sample before the
/// build is planned from every key read, with the next seed ([`build_set`]).
const SKETCH_SEEDS: u64 = 3;

/// The passes that the distinct keys of a hashed form take, one after the other: the units of the
/// hash function, then the ranges of the order of the ids ([`KeySource::passed`]).
pub(crate) const PASSES: u64 = 2;

/// Choices made when a dictionary is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BuildOptions {
    /// How dense ids, and with them graph order, are assigned.
    pub order: IdOrder,
    /// The kind of the keys, instead of detecting it (`ids="string"` is
    /// `Some(KeyKind::Bytes)`).
    pub kind: Option<KeyKind>,
    /// Whether integer keys in sorted order may be collected in a bitmap (then kept as
    /// a rank bitmap when they are dense enough). [`build_set`] turns it off
    /// and starts again when a key is outside `0..2^32`.
    pub dense: bool,
    /// Seed of the key hash. A build that meets two keys with the same 128-bit hash, or
    /// a part no pilot can solve (never seen; possible only with crafted input), is
    /// retried by [`build_set`] with the next seed.
    pub hash_seed: u64,
    /// An upper bound on the distinct keys of the input, when the caller knows one
    /// from the input alone (a text of `b` bytes holds at most `b / 2 + 1` keys: two per
    /// row, a row being at least `0 0` and a line end). A bitmap is kept only when the
    /// largest key is below 64 times the keys, so a key at or above 64 times this
    /// bound can only end in the hashed form: the bitmap stops there, and the hashed
    /// form is built at any budget. Until then the bitmap holds at most 64 bits, 8
    /// bytes, per key of the bound.
    pub max_keys: Option<u64>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            order: IdOrder::Natural,
            kind: None,
            dense: true,
            hash_seed: 0,
            max_keys: None,
        }
    }
}

impl BuildOptions {
    /// These options with `order`.
    #[must_use]
    pub fn with_order(mut self, order: IdOrder) -> Self {
        self.order = order;
        self
    }
}

/// What takes the batches of a chunk ([`KeySource::read_chunk`]).
pub type Batches<'f> = dyn FnMut(u64, &[Keys<'_>]) -> Result<(), DictionaryError> + 'f;

/// An input that can be read in chunks, possibly in parallel and more than once.
///
/// Chunk boundaries are a property of the input (a file's blocks, a table's row
/// groups), not of the machine. Positions name where each key was seen: any `u64` that
/// increases along the input (a byte offset, or `2 * row + column`). "First appearance"
/// is the smallest position; two different keys at the same position are ordered by
/// key.
pub trait KeySource: Sync {
    /// The Arrow type of the identifier column.
    fn column(&self) -> IdColumnType;

    /// Number of chunks.
    fn chunks(&self) -> usize;

    /// The threads on which the next part of the build runs, in a pool made for it: each
    /// read of the chunks, and the build of their dictionary. The caller's own pool when
    /// `None`. They may fall when the source is [told](Self::collected) what was read.
    fn threads(&self) -> Option<NonZeroUsize> {
        None
    }

    /// Called when the budget did not hold what the chunks are read in on
    /// [`threads`](Self::threads): whether these are now the fewer `threads` given, and the
    /// chunks are read again.
    fn fewer_threads(&self, threads: NonZeroUsize) -> bool {
        let _ = threads;
        false
    }

    /// Called before each read of the chunks, which may hold memory while it lasts.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Budget`] if that memory does not fit.
    fn begin(&self) -> Result<(), DictionaryError> {
        Ok(())
    }

    /// Called after each read of the chunks begun by [`begin`](Self::begin), whatever
    /// its outcome: the memory it held can be given back.
    fn end(&self) {}

    /// Called once every chunk is read and its distinct keys are collected, before
    /// their dictionary is built, with what the read found of them. Called once more,
    /// with what holds whatever the keys ([`Collected::sure`]), when the build then fails
    /// on its budget after `keys` gave figures that rest on the keys' hashes
    /// ([`Collected::likely`]). When the budget did not hold the bitmap of integer keys
    /// beside the chunks read, the keys are read again and counted without it, and
    /// `keys` gives what they take in a budget that holds it: the build then ends in the
    /// bitmap's refusal, unless an error from here ends it first. Where that error is of the
    /// budget and one thread reads the keys ([`fewer_threads`](Self::fewer_threads)) with
    /// the bitmap, `keys` comes a last time, counted by it. A key the bitmap
    /// cannot hold ends the count: the keys are read once more, for the hashed form.
    ///
    /// Where [`threads`](Self::threads) are fewer after it, the build goes on with those,
    /// and reads the keys again when what they were read in is more than those hold.
    ///
    /// # Errors
    ///
    /// Any error, which ends the build there.
    fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
        let _ = keys;
        Ok(())
    }

    /// Called while the dictionary is built: `keys` more distinct keys are through one of its
    /// `PASSES`.
    fn passed(&self, keys: u64) {
        let _ = keys;
    }

    /// Calls `f` with the identifiers of chunk `chunk`, batch after batch in input order: the
    /// columns of consecutive rows, of one length but for one with no key in these rows, and the
    /// position of the first key. The keys of a row have the next positions, then those of the
    /// next row. Of columns that are coded ([`Keys::Coded`]), each has one dictionary in a chunk,
    /// and the source holds in its memory a bit for each value of these, for what `f` keeps of
    /// them.
    ///
    /// It must not use [`everygraph_core::par`] itself: the chunk is already one task
    /// of a parallel loop that holds a [`Worker`] while it runs, and a nested parallel
    /// call would let this thread start another chunk meanwhile. (Should it happen,
    /// [`Collector::worker`] does not wait for a worker the same thread holds: it asks
    /// the budget for one more, or fails with [`DictionaryError::Budget`]; and a bitmap
    /// that asks the workers for their room does not wait for the room of a worker the
    /// same thread holds: its block may be refused.)
    ///
    /// # Errors
    ///
    /// The input could not be read, or `f` failed (its error is passed through).
    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError>;
}

/// Keys that did not fit the column's kind: invalid rows (`docs/spec/graph-semantics.md`
/// § 2.3). They are left out of the dictionary; a look-up of one finds nothing. The
/// reader reports them with their lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InvalidKeys {
    /// How many were met.
    pub count: u64,
    /// Of them, those longer than [`MAX_KEY_BYTES`](super::MAX_KEY_BYTES), which no kind
    /// takes.
    pub too_long: u64,
    /// The first ones by position (at most 16), with the key shortened to 64 bytes.
    pub first: Vec<InvalidKey>,
}

/// One key that did not fit the column's kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidKey {
    /// Where it was seen.
    pub position: u64,
    /// The key (its first 64 bytes, as text).
    pub key: String,
    /// Whether it is longer than [`MAX_KEY_BYTES`](super::MAX_KEY_BYTES).
    pub too_long: bool,
}

impl InvalidKeys {
    fn add(&mut self, position: u64, key: Key<'_>) {
        let too_long = matches!(key, Key::Bytes(b) if b.len() > MAX_KEY_BYTES);
        self.count += 1;
        self.too_long += u64::from(too_long);
        let full = self.first.len() >= MAX_EXAMPLES;
        if full && self.first.last().is_some_and(|l| l.position <= position) {
            return;
        }
        let key = match key {
            Key::Int(v) => v.to_string(),
            Key::UInt(v) => v.to_string(),
            Key::Bytes(b) => String::from_utf8_lossy(&b[..b.len().min(64)]).into_owned(),
        };
        let at = self.first.partition_point(|k| k.position <= position);
        self.first.insert(
            at,
            InvalidKey {
                position,
                key,
                too_long,
            },
        );
        self.first.truncate(MAX_EXAMPLES);
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        self.count += other.count;
        self.too_long += other.too_long;
        self.first.extend(other.first.iter().cloned());
        self.first
            .sort_by(|a, b| (a.position, &a.key).cmp(&(b.position, &b.key)));
        self.first.truncate(MAX_EXAMPLES);
    }
}

/// What [`Worker::add`] did with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    /// The key is in the dictionary.
    Kept,
    /// The key does not fit the column's kind: an invalid row, left out and counted.
    Invalid,
}

/// A set of identifiers and what its build left out.
#[derive(Debug)]
#[non_exhaustive]
pub struct Built<'a, S> {
    /// The set.
    pub set: Set<'a, S>,
    /// The keys that were invalid rows.
    pub invalid: InvalidKeys,
    /// Whether some key, hexadecimal or a UUID, had an uppercase letter, which the dictionary
    /// does not keep: the key in two cases is one.
    pub lowered: bool,
}

/// Builds the set of the keys of `source`: chooses the key kind from the first
/// [`SAMPLE_SIZE`](super::SAMPLE_SIZE) keys (unless the options give it), reads every
/// chunk in parallel through a [`Collector`], and builds. A key of text that does not fit the
/// kind of the first keys makes the kind [`KeyKind::Bytes`], and the chunks are read again: one
/// address in two cases is then one node where every key of a column is an address of its form.
/// Any other key
/// that does not fit is an invalid row, reported in [`Built::invalid`]. When two keys collide on
/// their 128-bit hash or a part cannot be solved, the build is repeated with the next
/// hash seed. The ids and the sections are the same at any thread count and any budget:
/// the bitmap of dense integer keys is chosen from the keys alone, and a budget that
/// cannot hold it is refused, never answered with the hashed form (ADR 0014): once
/// the keys are read again and counted, so that the source is told what the bitmap
/// takes ([`KeySource::collected`]).
///
/// # Errors
///
/// [`DictionaryError::Budget`] when even the smallest working set does not fit the
/// accountant's budget (a bitmap's names the most it takes for the keys counted),
/// [`DictionaryError::TooManyNodes`] at 2^32 distinct keys,
/// [`DictionaryError::NoHashFunction`] when every seed failed,
/// [`DictionaryError::Unsupported`] before a key is read for a column type or a kind
/// the dictionary cannot store (a width outside 1 to 64 bytes) or a kind that does not
/// fit the column, and read, scratch and input errors.
pub fn build_set<'a, Sc: Scratch>(
    source: &dyn KeySource,
    options: &BuildOptions,
    accountant: &'a dyn MemoryAccountant,
    scratch: &'a Sc,
) -> Result<Built<'a, Sc::Source>, DictionaryError> {
    let column = source.column();
    check_stored(column, options.kind)?;
    let (mut kind, sample_dense, mut lowercase) = match options.kind {
        Some(kind) if kind.fits_column(column) => (kind, true, Lowercase::default()),
        Some(_) => {
            return Err(DictionaryError::Unsupported(
                "the kind given does not fit the column",
            ));
        }
        None => {
            source.begin()?;
            let detected = detect_from(source);
            source.end();
            detected?
        }
    };
    let is_given = options.kind.is_some();
    let mut options = *options;
    options.dense = options.dense && sample_dense;
    // What the source was told of the keys collected, the seeds whose sketch disagreed
    // with its sample, and the seeds whose build failed.
    let mut told: Option<Collected> = None;
    let (mut disagreed, mut failed) = (0, 0);
    // The refusal of a bitmap that the budget did not hold while the keys were read, and
    // the source's of the keys then counted without it, before one thread read them.
    let (mut bitmap_refused, mut refused_on_all) = (None, None);
    // Whether the source goes on with `threads` threads, fewer than before.
    let on_fewer = |threads: fn(usize) -> usize| {
        let before = source.threads().map_or(1, NonZeroUsize::get);
        NonZeroUsize::new(threads(before))
            .is_some_and(|fewer| fewer.get() < before && source.fewer_threads(fewer))
    };
    loop {
        scratch.set_aside(0)?;
        let mut collector = Collector::new(column, kind, &options, accountant, scratch)?;
        collector.lower(lowercase);
        collector.leave_rooms()?;
        if bitmap_refused.is_some() {
            collector.count();
        }
        match on(source, || collect(source, &mut collector)) {
            Ok(()) => {}
            // A key outside 0..2^32: the hashed form, which gives the same ids. One met
            // in a count of the keys of a refused bitmap ends the bitmap in any budget:
            // the keys are read once more, for the hashed form.
            Err(DictionaryError::NotDense) if options.dense || collector.counts() => {
                options.dense = false;
                bitmap_refused = None;
                continue;
            }
            // One thread does not hold the bitmap either.
            Err(e @ DictionaryError::Budget(_)) if refused_on_all.is_some() => {
                return Err(refused_on_all.unwrap_or(e));
            }
            // The budget does not hold the bitmap beside the blocks read. The keys are
            // read again to count them, as those of a hashed form are but for the
            // tables, which keep the sample alone, and in a set that makes no bitmap:
            // a larger budget that holds the bitmap is then named from what they give.
            Err(DictionaryError::Budget(e)) if told.is_none() && e.purpose == BITMAP => {
                options.dense = false;
                bitmap_refused = Some(e);
                continue;
            }
            Err(DictionaryError::Budget(_)) if on_fewer(|before| before / 2) => continue,
            Err(e) => return Err(e),
        }
        let (read, hashed) = (collector.read(), collector.dense.is_none());
        // The bitmap that was refused, which holds every key counted: their form, and
        // what the set of them holds, when the budget held the tables that count it.
        let refused = bitmap_refused.take().zip(collector.largest());
        let counted = collector.counted();
        let formed = |keys: Collected| match refused {
            Some((_, largest)) => keys.in_bitmap(largest, counted),
            None => keys,
        };
        // Tells the source of keys: whether the build has more room from there; or its refusal
        // of keys counted without their bitmap, which one thread may hold: the bounds of
        // that count are above the keys that it counts.
        let tell = |keys: &Collected| match tell(source, keys, accountant) {
            Err(e @ DictionaryError::Budget(_)) if refused.is_some() && on_fewer(|_| 1) => {
                Ok(Err(e))
            }
            answer => answer.map(Ok),
        };
        let finished = on(source, || collector.finish());
        scratch.set_aside(0)?;
        let distinct = match finished {
            Ok(distinct) => distinct,
            // The sample did not fit: the source is told the keys read.
            Err(e @ DictionaryError::Budget(_)) if told.is_none() && hashed => {
                let read = formed(Collected::of_read(read));
                options.dense |= refused.is_some();
                match tell(&read)? {
                    Ok(true) => told = Some(read),
                    Ok(false) => told = Some(replanned(source, Some(&read), e, accountant)?),
                    Err(e) => refused_on_all = Some(e),
                }
                continue;
            }
            Err(e) => {
                told = Some(replanned(source, told.as_ref(), e, accountant)?);
                continue;
            }
        };
        // Text whose first keys had one form: once another has not, it is kept as it is written,
        // but for the columns whose keys all have theirs.
        if !is_given && column == IdColumnType::Utf8 {
            let is_all = kind != KeyKind::Bytes && distinct.invalid().count == 0;
            let whole = distinct.of_whole_columns;
            if !is_all && (kind, lowercase) != (KeyKind::Bytes, whole) {
                (kind, lowercase, told) = (KeyKind::Bytes, whole, None);
                continue;
            }
        }
        if let Some((refusal, largest)) = refused {
            // A sketch that disagrees with its sample is not read again: the bitmap of
            // a larger budget counts the keys itself.
            let keys = distinct.collected();
            let keys = formed(if keys.agrees { keys } else { keys.sure() });
            drop(distinct);
            // The bitmap fits beside the chunks read, in more room.
            options.dense = true;
            let roomier = match tell(&keys)? {
                Ok(roomier) => roomier,
                Err(e) => {
                    refused_on_all = Some(e);
                    continue;
                }
            };
            told = Some(if roomier {
                keys
            } else {
                // A source that takes what it is told leaves the bitmap's refusal, which
                // names what the bitmap takes: at the most, when it was not counted.
                let most = counted.map_or_else(
                    || DenseBits::bytes_at_most(keys.keys, largest),
                    |set| set.filled,
                );
                let most = InsufficientBudget::new(BITMAP, most, refusal.available);
                let refusal = DictionaryError::Budget(refusal);
                replanned(source, Some(&keys), refusal, accountant).map_err(|e| match e {
                    DictionaryError::Budget(e) if e.purpose == BITMAP => most.into(),
                    told => told,
                })?
            });
            continue;
        }
        if told.is_none() {
            let collected = distinct.collected();
            let collected = if disagreed == SKETCH_SEEDS {
                collected.sure()
            } else if collected.agrees {
                collected
            } else {
                // Keys chosen against this seed's hash: read again with the next one;
                // after `SKETCH_SEEDS` such seeds, planned from every key read and
                // built with a seed none of them is.
                disagreed += 1;
                options.hash_seed = options.hash_seed.wrapping_add(1);
                continue;
            };
            let fell = tell(&collected)?.unwrap_or(false);
            told = Some(collected);
            // Fewer threads read the keys in smaller runs.
            if let (true, Some(runs), Some(threads)) = (fell, scratch.in_memory(), source.threads())
                && collected.stored(runs).in_memory()
                    > collected.stored_again(widen(threads.get())).in_memory()
            {
                continue;
            }
        }
        if let (Some(runs), Some(told)) = (scratch.in_memory(), &told) {
            scratch.set_aside(told.stored(runs).in_memory())?;
        }
        let invalid = distinct.invalid().clone();
        let lowered = distinct.lowered;
        match on(source, || distinct.build(&|keys| source.passed(keys))) {
            Ok(set) => {
                scratch.set_aside(0)?;
                return Ok(Built {
                    set,
                    invalid,
                    lowered,
                });
            }
            Err(
                DictionaryError::HashCollision
                | DictionaryError::Unsolvable
                | DictionaryError::Uneven,
            ) => {
                failed += 1;
                if failed == MAX_SEEDS {
                    return Err(DictionaryError::NoHashFunction { seeds: failed });
                }
                options.hash_seed = options.hash_seed.wrapping_add(1);
            }
            Err(e) => told = Some(replanned(source, told.as_ref(), e, accountant)?),
        }
    }
}

/// Runs `f`, a part of the build of `source`, on the source's threads.
fn on<R: Send>(
    source: &dyn KeySource,
    f: impl FnOnce() -> Result<R, DictionaryError> + Send,
) -> Result<R, DictionaryError> {
    match source.threads() {
        Some(threads) => par::with_threads(threads, f)?,
        None => f(),
    }
}

/// Tells `source` of `keys` ([`KeySource::collected`]): whether the build has more room from
/// there, on fewer threads than the keys were read on or in a larger budget of `accountant`.
///
/// # Errors
///
/// The source's, which ends the build.
fn tell(
    source: &dyn KeySource,
    keys: &Collected,
    accountant: &dyn MemoryAccountant,
) -> Result<bool, DictionaryError> {
    let read_in = (source.threads(), accountant.available());
    source.collected(keys)?;
    let (threads, available) = (source.threads(), accountant.available());
    Ok(threads != read_in.0 || available > read_in.1)
}

/// The kind of the column, from its first keys, whether those keys allow the
/// bitmap (integers in `0..2^32`), and the forms that whole columns of text of other forms have.
/// The keys are looked at as they are read, row by row, not kept.
fn detect_from(source: &dyn KeySource) -> Result<(KeyKind, bool, Lowercase), DictionaryError> {
    let column = source.column();
    let mut detector = Detector::new(column);
    let forms = Forms::default();
    // Whether every key that is an integer is in `0..2^32`.
    let mut dense = true;
    for chunk in 0..source.chunks() {
        let r = source.read_chunk(chunk, &mut |_, columns| {
            let rows = columns.iter().map(|keys| keys.len()).max().unwrap_or(0);
            for row in 0..rows {
                let with_key = |(_, keys): &(usize, &Keys<'_>)| row < keys.len();
                for (at, keys) in columns.iter().enumerate().filter(with_key) {
                    if detector.is_full() {
                        return Err(DictionaryError::NotDense);
                    }
                    let key = keys.key(row);
                    detector.add(key);
                    if column == IdColumnType::Utf8 {
                        forms.see(Forms::place(at, columns.len()), key);
                    }
                    dense &= int_code(column, key)
                        .is_none_or(|code| dense_index(column, code).is_some());
                }
            }
            Ok(())
        });
        match r {
            Ok(()) => {}
            Err(DictionaryError::NotDense) if detector.is_full() => break,
            Err(e) => return Err(e),
        }
    }
    let kind = detector.kind();
    let lowercase = match kind {
        KeyKind::Bytes => forms.of_whole_columns(),
        _ => Lowercase::default(),
    };
    Ok((kind, dense && kind == KeyKind::Integers, lowercase))
}

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(accountant: &dyn MemoryAccountant) -> DictionaryError {
    DictionaryError::Budget(InsufficientBudget::new(
        DISTINCT_KEYS,
        1 << 16,
        accountant.available(),
    ))
}

/// Bytes a piece of [`for_each_record_chunk`] holds at most, but for one record.
pub(crate) const READ_PIECE: usize = 1 << 20;

/// Reads `source` in pieces of records of `record` bytes (as many as `most` bytes hold,
/// at least one) and calls `f` with each piece's first record index and bytes: from the
/// source's own memory when it holds its bytes there, else through a buffer of one
/// piece, reserved against `accountant` while it reads.
pub(crate) fn for_each_record_chunk(
    source: &dyn ByteSource,
    record: usize,
    most: usize,
    accountant: &dyn MemoryAccountant,
    mut f: impl FnMut(u64, &[u8]) -> Result<(), DictionaryError>,
) -> Result<(), DictionaryError> {
    let record = record.max(1);
    let total = source.len() / widen(record);
    let per_read = index(total.min(widen((most / record).max(1))));
    let held = source.as_slice();
    let buffer = if held.is_some() { 0 } else { per_read * record };
    let pages = accountant.pages();
    let reserved = pages.rounding().block(widen(buffer));
    let _buffer = Reservation::new(accountant, "id dictionary read buffer", reserved)?;
    let mut buf = filled(pages, buffer, 0_u8)?;
    let mut i = 0_u64;
    while i < total {
        let count = index((total - i).min(widen(per_read)));
        let (at, len) = (i * widen(record), count * record);
        let bytes = match held {
            Some(all) => &all[index(at)..index(at) + len],
            None => {
                source.read_at(at, &mut buf[..len])?;
                &buf[..len]
            }
        };
        f(i, bytes)?;
        i += widen(count);
    }
    Ok(())
}
