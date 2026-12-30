// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a build needs of the budget: the sizes of its passes, and what the read of an
//! input found of its distinct keys ([`Collected`]).

use everygraph_core::{MemoryAccountant, Rounding, math, widen};

use super::phases::{
    BUCKET_LISTS, BUF, HASH, PART_LISTS, UNIT_ENTRY, bucket_bytes, located_header,
};
use super::runs::sample_bytes;
use super::{
    BUCKET_SMALL, KeySource, READ_WINDOW, RUN_INDEX, SAMPLE_BITS, SKETCH_BYTES, SKETCHED_BASE,
    SMALLEST_ARENA, SMALLEST_KEYS, SMALLEST_RUN, WORKER_BASE, above, below, mean_at_most, tell,
    worker_cap,
};
use crate::ids::dense::{DenseBits, RankBitmap, SetBytes};
use crate::ids::hash::FINE_BITS;
use crate::ids::kind::MAX_KEY_BYTES;
use crate::ids::lengths::KeyLengths;
use crate::ids::mphf::{Part, part_bits_for};
use crate::ids::scratch::{WRITE_BUFFER, placing};
use crate::ids::table::KeyTable;
use crate::ids::{DictionaryError, IdOrder};

/// What [`build_set`] needs at the least, beside the blocks it reads
/// ([`bitmap_least`], [`hashed_least`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Working {
    /// While the blocks are read: one worker's base, or the bitmap.
    pub(crate) collecting: u64,
    /// Once they are given back: the least room from which the passes that make the
    /// dictionary of the keys collected all fit, in it and in every larger one.
    pub(crate) building: u64,
}

impl Working {
    /// These needs and those of `other`, one after the other.
    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            collecting: self.collecting.max(other.collecting),
            building: self.building.max(other.building),
        }
    }

    /// These needs with `held` bytes held beside them.
    pub(crate) fn beside(self, held: u64) -> Self {
        Self {
            collecting: self.collecting.saturating_add(held),
            building: self.building.saturating_add(held),
        }
    }

    /// These needs of a hashed form whose keys come from the set `held`, which took
    /// `collecting` while the blocks were read and is held, settled, while the form is
    /// built.
    pub(crate) fn after(self, collecting: u64, held: SetBytes) -> Self {
        Self {
            collecting,
            building: held.settled + self.building,
        }
    }
}

/// The most that the files of a dictionary's scratch hold at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stored {
    /// While it is built, the runs of the keys read among them; or while its sections are
    /// copied ([`in_memory`](Self::in_memory)).
    pub(crate) building: u64,
    /// Its sections.
    pub(crate) built: u64,
}

/// The buffer in which a job copies the sections of a dictionary, one after the other.
const COPYING: u64 = 1 << 20;

impl Stored {
    fn of(building: u64, built: u64) -> Self {
        Self {
            building: building.max(2 * built),
            built,
        }
    }

    /// What they take of a memory that holds them, while they are built: while the sections are
    /// copied, the buffer too.
    pub(crate) fn in_memory(self) -> u64 {
        self.building.max(2 * self.built + COPYING)
    }

    /// Of these files, and then of those of `next`, made beside the sections of the first.
    pub(crate) fn then(self, next: Self) -> Self {
        let built = self.built.saturating_add(next.built);
        let building = self.building.max(self.built.saturating_add(next.building));
        if self.built == 0 {
            next
        } else {
            Self::of(building, built)
        }
    }

    /// Of the bitmap of integer keys that holds `resident` bytes.
    fn bitmap(resident: u64) -> Self {
        Self::of(0, resident + widen(WRITE_BUFFER))
    }

    /// Of the hashed form of keys of `lengths`, which holds `resident` bytes:
    /// its runs, `runs` bytes if they are known, then a record of each key in the buckets of
    /// phase C, and from there the ranges of phase D and the sections. The integers of a
    /// bitmap are records without a position or a length.
    fn hashed(lengths: &KeyLengths, resident: u64, integers: bool, runs: Option<u64>) -> Self {
        let (keys, bytes) = (lengths.keys(), lengths.bytes());
        let (in_run, in_bucket, in_section) = if integers { (24, 8, 8) } else { (28, 20, 16) };
        // Their index and their sample.
        let runs = runs.unwrap_or_else(|| {
            let records = keys * in_run + bytes;
            records + (records >> 6) + (1 << 20)
        });
        let buckets = keys * in_bucket + bytes;
        let ranges = keys * 8;
        let built = resident + keys * in_section + bytes + widen(WRITE_BUFFER);
        Self::of(buckets + runs.max(ranges + built), built)
    }

    /// Of the hashed form of keys of `lengths`, which holds `resident` bytes, and
    /// of what `workers` workers hold beside the least of one ([`SKETCHED_BASE`]) while they
    /// collect them from the keys `read`, each as often as it is there: enough whichever
    /// worker reads which key, by the lesser of two bounds.
    ///
    /// - No table is spilled before the end: each holds every key, with room for its run.
    /// - Every key read is spilled as often as it is read. The workers hold their bases and
    ///   room for their smallest runs, and what their tables take more, they give back or
    ///   leave to the last of them ([`Collector`](super::Collector)).
    fn reading(lengths: &KeyLengths, resident: u64, read: &KeyLengths, workers: u64) -> Self {
        let (keys, bytes) = (lengths.keys(), lengths.bytes());
        let base = workers.saturating_mul(SKETCHED_BASE + SMALLEST_RUN);
        let spilled = runs_bytes(read, smallest_runs(read) + workers);
        let within = |tables: u64, runs| {
            let files = Self::hashed(lengths, resident, false, Some(runs));
            Self {
                building: files.building.max(base.saturating_add(tables)),
                ..files
            }
        };
        let all_spilled = within(spilled, spilled);
        if !KeyTable::can_hold(keys, bytes) {
            return all_spilled;
        }
        let table = KeyTable::bytes_for(keys, bytes).1 + KeyTable::run_bytes_for(keys, bytes);
        let runs = workers.saturating_mul(KeyTable::run_bytes_for(keys, bytes) + RUN_INDEX);
        let none_spilled = within(workers.saturating_mul(table + RUN_INDEX), runs.min(spilled));
        if none_spilled.building < all_spilled.building {
            none_spilled
        } else {
            all_spilled
        }
    }

    /// Of the dictionary of the keys of `lengths`, before `read` keys are read on `workers`
    /// workers, in the form that the dense rule gives them, the largest `largest` if they
    /// are integers the bitmap holds.
    pub(crate) fn ahead(
        lengths: &KeyLengths,
        largest: Option<u64>,
        (read, workers): (u64, u64),
    ) -> Self {
        Self::formed(lengths, largest, |resident| {
            Self::reading(lengths, resident, &lengths.scaled(read), workers)
        })
    }

    /// About the files of the same dictionary, read by up to so many `workers` within a ledger of
    /// `ledger` bytes, of which `blocks` are for the blocks that they read. So many of the keys
    /// sampled are distinct ([`likely_spilled`]).
    pub(crate) fn likely(
        lengths: &KeyLengths,
        largest: Option<u64>,
        (read, sampled): (u64, (u64, u64)),
        (workers, [ledger, blocks]): (u64, [u64; 2]),
    ) -> Self {
        Self::formed(lengths, largest, |resident| {
            // They are made before a block is there.
            let workers = workers.clamp(1, worker_cap(ledger));
            let table = (ledger.saturating_sub(blocks) / workers).saturating_sub(SKETCHED_BASE);
            let full = KeyTable::full_at(lengths.keys(), lengths.bytes(), table);
            let spilled = likely_spilled(lengths.keys(), read / workers, full, sampled);
            // The index of a run is little beside its keys: one is counted for each worker.
            let runs = runs_bytes(&lengths.scaled(workers.saturating_mul(spilled)), workers);
            Self::hashed(lengths, resident, false, Some(runs))
        })
    }

    /// Of the keys of `lengths` in the form that the dense rule gives them, the largest `largest`
    /// if they are integers the bitmap holds: `hashed`, of what the form holds, where they are
    /// hashed as they are read.
    fn formed(
        lengths: &KeyLengths,
        largest: Option<u64>,
        hashed: impl FnOnce(u64) -> Self,
    ) -> Self {
        let largest = largest.and_then(|m| u32::try_from(m).ok());
        if let Some(max) = largest.filter(|&m| dense_enough(lengths.keys(), Some(m))) {
            return Self::bitmap(RankBitmap::bytes(DenseBits::words_through(max)));
        }
        let resident = hashed_resident(lengths.keys(), None);
        match largest {
            // Collected in the bitmap.
            Some(_) => Self::hashed(lengths, resident, true, None),
            None => hashed(resident),
        }
    }
}

/// The fewest bytes that the keys of `lengths`, of this `width` if they have one, take in the
/// sections of their set, whatever other keys it has (`docs/spec/eg-ids.md` § 2): a key and its id,
/// and where it ends if there is no one width; or, of integers that a bitmap may hold, the largest
/// `largest`, a bit for each up to that.
pub(crate) fn sections_least(
    lengths: &KeyLengths,
    width: Option<u64>,
    largest: Option<u64>,
) -> u64 {
    let of_each = if width.is_some() { 4 } else { 4 + 8 };
    let hashed = lengths.bytes() + lengths.keys() * of_each;
    largest.map_or(hashed, |largest| hashed.min(largest / 8))
}

/// About how many keys a worker spills that reads `read` of `keys` keys, were each as likely as
/// another: its table is full with `held` of them, and a key that comes back before that is spilled
/// once. Rows are often together by one of their ends, and then a key comes back sooner. Of the keys
/// `sampled` so many are `distinct`: a table that holds as many, of a worker that reads no fewer
/// keys, sees each as often or more.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an estimate"
)]
fn likely_spilled(keys: u64, read: u64, held: u64, (distinct, sampled): (u64, u64)) -> u64 {
    let reads = read as f64;
    // A table that is not full before the end has these; one that holds a part of the keys is full
    // after so many reads.
    let part = held.max(1) as f64 / keys.max(1) as f64;
    let full = if part < 1.0 {
        reads * part / -math::ln(1.0 - part)
    } else {
        0.0
    };
    let spilled = met(keys, read).max(full as u64);
    if (1..=held).contains(&distinct) && sampled <= read {
        spilled.min((reads * distinct as f64 / sampled as f64) as u64)
    } else {
        spilled
    }
}

/// The most bytes of `runs` runs that have the keys `spilled`, and of their sample. The sample takes
/// one key in 1,024, by their hashes: 16 times that, and a few of the longest, are counted.
fn runs_bytes(spilled: &KeyLengths, runs: u64) -> u64 {
    let records = (spilled.keys().saturating_mul(28)).saturating_add(spilled.bytes());
    (records + records / 64)
        .saturating_add(runs.saturating_mul(RUN_INDEX))
        .saturating_add(4 * widen(MAX_KEY_BYTES))
}

/// The most runs of full tables in which the keys `read` are spilled, whichever worker reads which
/// key and whenever its table is spilled; each worker has one more, at the end. A table is full
/// with [`SMALLEST_KEYS`] keys, or its keys and the next one take [`SMALLEST_ARENA`] bytes, so that
/// two runs in a row do.
fn smallest_runs(read: &KeyLengths) -> u64 {
    let long = read.longest(1) * SMALLEST_KEYS >= SMALLEST_ARENA;
    let of_bytes = if long {
        2 * read.bytes() / SMALLEST_ARENA
    } else {
        0
    };
    read.keys() / SMALLEST_KEYS + of_bytes
}

/// What is known of the sample that sizes the passes of a hashed form
/// ([`Distinct::build`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sampled {
    /// Nothing: its keys follow their hashes, four standard deviations around their
    /// share.
    Unknown,
    /// The parts it gave the hash function, `2^bits`.
    Parts(u32),
    /// Its keys and their bytes.
    Keys { keys: u64, bytes: u64 },
}

impl Sampled {
    /// The part bits the sample gave, when they are known.
    fn bits(self) -> Option<u32> {
        match self {
            Self::Unknown => None,
            Self::Parts(bits) => Some(bits),
            Self::Keys { keys, .. } => Some(part_bits_for(keys << SAMPLE_BITS)),
        }
    }
}

/// The parts the sample of `keys` keys gives a hash function, as part bits: at the least
/// and at the most, its count four standard deviations above and below its mean.
fn part_bits_range(keys: u64) -> (u32, u32) {
    let parts = |sampled: u64| part_bits_for(sampled << SAMPLE_BITS);
    (
        parts(below(keys >> SAMPLE_BITS)),
        parts(above(keys >> SAMPLE_BITS)),
    )
}

/// The most the hash function of `keys` keys holds in `2^bits` parts, or in as many as
/// its sample may give: the start of each part's slots and the parts.
pub(crate) fn hashed_resident(keys: u64, bits: Option<u32>) -> u64 {
    let parts = 1_u64 << bits.unwrap_or(part_bits_range(keys).1);
    // Each part rounds its buckets and its slots up, and has its own header.
    Part::bytes_for(u32::try_from(keys).unwrap_or(u32::MAX)) + parts * (Part::bytes_for(1) + 4)
}

/// The lists of a hash function of `parts` parts: the parts and the start of each part's
/// slots.
pub(crate) fn hash_function_lists(parts: u64) -> u64 {
    parts * widen(size_of::<Part>() + size_of::<u32>())
}

/// What [`build_set`] needs at the least for integer keys from 0 kept in a bitmap,
/// the largest `largest`, collected in the set `held`: the rank bitmap is a copy of the
/// set once it is settled.
pub(crate) fn bitmap_least(held: SetBytes, largest: u32) -> Working {
    Working {
        collecting: held.filled + WORKER_BASE,
        building: held.settled + RankBitmap::bytes(DenseBits::words_through(largest)),
    }
}

/// What [`build_set`] needs at the least for the hashed form of keys of `lengths`,
/// its passes sized as `sample` says, by the sizes they take; counts that
/// follow the keys' hashes are taken four standard deviations above their mean, or, with
/// `anywhere`, as high as any keys can make them; its blocks rounded as `rounding` says.
pub(crate) fn hashed_least(
    lengths: &KeyLengths,
    sample: Sampled,
    anywhere: bool,
    rounding: Rounding,
) -> Working {
    Working {
        collecting: SKETCHED_BASE,
        building: Passes::new(lengths, sample, anywhere, rounding).least(),
    }
}

/// What the hashed form of keys of `lengths` takes in a ledger that leaves it `room` bytes, its
/// keys met among `read` read by `workers` workers: a table of the keys that each meets, as it
/// grows, and the passes in tasks of that room. No room holds the build because of it: it is
/// what a plan says, where [`hashed_least`] is what it is admitted with.
pub(crate) fn hashed_in(
    room: u64,
    lengths: &KeyLengths,
    (read, workers): (u64, u64),
    rounding: Rounding,
) -> Working {
    let workers = workers.clamp(1, worker_cap(room));
    let of_each = lengths.scaled(met(lengths.keys(), read / workers));
    let table = KeyTable::bytes_for(of_each.keys(), of_each.bytes()).1;
    let passes = Passes::new(lengths, Sampled::Unknown, false, rounding);
    Working {
        collecting: workers.saturating_mul(SKETCHED_BASE + table).min(room),
        building: passes.held(passes.split(task_bytes(room))).min(room),
    }
}

/// The keys of `keys` that `read` of them, each as likely as another, meet on average.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an estimate, held between two counts"
)]
fn met(keys: u64, read: u64) -> u64 {
    let of = keys.max(1) as f64;
    let met = of * (1.0 - math::exp(-(read as f64) / of));
    (met as u64).min(keys)
}

/// The least and the most bytes of a task of the phases.
const TASK_LEAST: u64 = 1 << 20;
const TASK_MOST: u64 = 1 << 30;

/// The bytes of a task of the phases when `available` bytes of the budget are free: an
/// eighth of them.
pub(super) fn task_bytes(available: u64) -> u64 {
    (available / 8).clamp(TASK_LEAST, TASK_MOST)
}

/// Bytes of a key of a sample of `sampled` keys of `bytes` bytes, on average.
pub(super) fn sampled_key(sampled: u64, bytes: u64) -> u64 {
    bytes.checked_div(sampled).unwrap_or(16)
}

/// Phase C's buckets for a sample of `sampled` keys of `key` bytes on average, in tasks
/// of `task` bytes: three times the bytes of the records estimated, at most one more
/// than the sample cuts.
pub(super) fn order_buckets(sampled: u64, key: u64, task: u64) -> u64 {
    let record = 8 + 4 + 4 + 4 + key;
    (sampled << SAMPLE_BITS)
        .saturating_mul(record * 3)
        .div_ceil(task)
        .clamp(1, sampled + 1)
}

/// The most records of a range of phase D for keys of `key` bytes on average, in tasks
/// of `task` bytes ([`Scatter::new`]).
fn range_records(key: u64, task: u64) -> u64 {
    (task / 3 / (8 + key)).max(1 << 12)
}

/// The write buffers phase C holds with phase D's ranges, `ranges` of them: one for each
/// range and at most three for the sections, each with its entries in the scatter's lists, which
/// are fewer than a bucket's.
fn writers(ranges: u64) -> u64 {
    (ranges + 3) * widen(WRITE_BUFFER + BUCKET_SMALL)
}

/// The passes of the hashed form of keys of some lengths, once the keys are collected:
/// the sizes [`Collector::finish`] and [`Distinct::build`] take, pass by pass. The
/// sample, a unit and a part take keys by their hashes, a share of the bytes
/// ([`KeyLengths::share`]). A phase-C bucket takes the keys between two keys of the
/// sample in their order, which may put the longest together, and a range of phase D
/// takes a count of keys that their number alone gives: at most the bytes of that many
/// of the longest keys. With `anywhere`, no count rests on the hashes: every key may
/// fall in one unit, one part and one bucket, and in the sample when it is not known.
struct Passes<'a> {
    lengths: &'a KeyLengths,
    sample: Sampled,
    anywhere: bool,
    /// How the pages round the blocks of the passes.
    rounding: Rounding,
    /// The keys of the sample and their bytes: known, or at the most.
    sampled: (u64, u64),
    /// Bytes of a key of the sample on average, by which the build splits its phases:
    /// known, or the keys' own; and, for the most buckets and ranges, that of a sample
    /// at its most.
    key: (u64, u64),
}

impl<'a> Passes<'a> {
    fn new(lengths: &'a KeyLengths, sample: Sampled, anywhere: bool, rounding: Rounding) -> Self {
        let sampled = match sample {
            Sampled::Keys { keys, bytes } => (keys, bytes),
            _ if anywhere => (lengths.keys(), lengths.bytes()),
            _ => lengths.share(1 << SAMPLE_BITS),
        };
        let key = match sample {
            Sampled::Keys { keys, bytes } => {
                let key = sampled_key(keys, bytes);
                (key, key)
            }
            _ => (lengths.mean(), sampled.1.div_ceil(sampled.0.max(1))),
        };
        Self {
            lengths,
            sample,
            anywhere,
            rounding,
            sampled,
            key,
        }
    }

    /// Bytes the sample holds.
    fn sample_bytes(&self) -> u64 {
        sample_bytes(self.sampled.0, self.sampled.1, self.rounding)
    }

    /// How tasks of `task` bytes split the phases: the most buckets of phase C and the
    /// most keys of the sample between two of them, the most ranges of phase D and the
    /// most keys of one, to the power of two above. The counts of buckets and ranges
    /// only grow as the task shrinks, and the keys of each only shrink.
    fn split(&self, task: u64) -> [u64; 4] {
        let (keys, sampled) = (self.lengths.keys(), self.sampled.0);
        let (key, longest) = self.key;
        [
            order_buckets(sampled, longest, task),
            sampled.div_ceil(order_buckets(sampled, key, task)),
            keys.div_ceil(range_records(longest, task)).max(1),
            keys.min(range_records(key, task).next_power_of_two()),
        ]
    }

    /// The most the passes hold with phase C in `buckets` buckets, `between` keys of the
    /// sample between two of them, and phase D in `ranges` ranges of at most
    /// `range_keys` keys ([`split`](Self::split)).
    fn held(&self, [buckets, between, ranges, range_keys]: [u64; 4]) -> u64 {
        let lengths = self.lengths;
        let keys = lengths.keys();
        let placed = |parts: u64| {
            if self.anywhere {
                (keys, lengths.bytes())
            } else {
                lengths.share(parts)
            }
        };
        let (sampled, sampled_bytes) = self.sampled;
        let sample = self.sample_bytes();
        let finish = SKETCHED_BASE
            + SKETCH_BYTES
            + widen(READ_WINDOW)
            + KeyTable::bytes_for(sampled, sampled_bytes).1
            + sample;
        // Phase B: the parts of each unit solved, the keys sent to their buckets. The
        // fewer parts a smaller sample gives make the larger units.
        let bits = self.sample.bits();
        let fewest = bits.unwrap_or(part_bits_range(keys).0);
        let (parts, units) = (1_u64 << fewest, 1_u64 << fewest.min(FINE_BITS));
        let per_unit = parts / units;
        let part_keys = if self.anywhere {
            keys
        } else {
            above(keys / parts).min(keys)
        };
        // The first id of each unit, until phase C ends.
        let unit_bases =
            ((1_u64 << bits.unwrap_or(part_bits_range(keys).1).min(FINE_BITS)) + 1) * 4;
        let held =
            sample + buckets * widen(BUCKET_SMALL) + hashed_resident(keys, bits) + unit_bases;
        // Until the last key is in its bucket.
        let buffers = buckets * widen(WRITE_BUFFER);
        let (unit_keys, unit_bytes) = placed(units);
        let part_keys = u32::try_from(part_keys).unwrap_or(u32::MAX);
        let header = widen(located_header(IdOrder::FirstAppearance, None));
        let (table, growing) = KeyTable::bytes_for(unit_keys, unit_bytes);
        let blocks = |count, bytes| bytes + self.rounding.most_of(count, bytes);
        let solving =
            blocks(per_unit, unit_keys * HASH) + Part::solver_bytes(part_keys, self.rounding);
        let sent = blocks(buckets + 1, unit_keys * header + unit_bytes);
        let solved = solving.max(sent)
            + per_unit * Part::bytes_for(part_keys)
            + per_unit * (BUF + PART_LISTS)
            + (buckets + 1) * BUCKET_LISTS
            + widen(UNIT_ENTRY);
        let unit = (widen(READ_WINDOW) + growing).max(table + solved);
        // Phase C: each bucket sorted, its ids given, its records sent to phase D's ranges;
        // its keys are read, and written once more. A bucket holds the keys between two
        // keys of the sample, 1,024 times the most the mean of that count is.
        let bucket_keys = if self.anywhere {
            keys
        } else {
            (mean_at_most(between) << SAMPLE_BITS).min(keys)
        };
        let keys = lengths.longest(bucket_keys);
        let records = bucket_keys * header + keys;
        let bucket = [records, bucket_keys, keys, bucket_keys];
        let bucket = bucket_bytes(bucket, ranges, self.rounding);
        finish
            .max(held + buffers + unit)
            .max(held + writers(ranges) + bucket.max(self.range(range_keys)))
    }

    /// The most phase D holds to place a range of at most `keys` keys: its records
    /// loaded and placed.
    fn range(&self, keys: u64) -> u64 {
        placing(Some(4), keys * 8, keys, self.rounding)
    }

    /// The least room from which the passes fit in every room. More room makes larger
    /// tasks, and a larger bucket may hold more of the longest keys: the passes may fit
    /// a room and not a larger one, so the rooms are tried from the largest task down,
    /// one run of tasks that split the phases alike at a time, to the first that does
    /// not hold what its tasks take.
    fn least(&self) -> u64 {
        let sample = self.sample_bytes();
        let mut task = TASK_MOST;
        // Every room from here fits.
        let mut fits_from = u64::MAX;
        loop {
            let split = self.split(task);
            let needs = self.held(split);
            // The least task that splits the phases as `task` does.
            let (mut low, mut high) = (TASK_LEAST, task);
            while low < high {
                let mid = low + (high - low) / 2;
                if self.split(mid) == split {
                    high = mid;
                } else {
                    low = mid + 1;
                }
            }
            // The least room whose tasks are of `low` bytes or more.
            let from = if low == TASK_LEAST {
                0
            } else {
                sample + 8 * low
            };
            if needs > from {
                return needs.min(fits_from);
            }
            fits_from = from;
            task = low - 1;
        }
    }
}

/// A dense integer dictionary is a bitmap of `max + 1` bits; it is used only when that
/// is at most this many bits per key — 8 bytes, below the 12.3 bytes per key of the
/// hashed form of 8-byte keys (key, slot to id, hash function).
pub(crate) const DENSE_BITS_PER_KEY: u64 = 64;

/// Tells the source again what it was `told` of its keys, when their build `failed` on its
/// budget and what `told` gave rests on the keys' hashes, which keys chosen against them can
/// break. The build has given back all it held of `accountant`.
///
/// The source is told what holds whatever the keys ([`Collected::sure`]). The passes need
/// more than the room they failed in: what they held of it, and what they were refused.
///
/// A source that then goes on with fewer threads, or in a larger budget, has that room. The
/// figures it was told are returned, and the keys are read again.
///
/// # Errors
///
/// The refusal of the source, in place of `failed`, or `failed`: any other error, and a
/// refusal that nothing changes.
pub(super) fn replanned(
    source: &dyn KeySource,
    told: Option<&Collected>,
    failed: DictionaryError,
    accountant: &dyn MemoryAccountant,
) -> Result<Collected, DictionaryError> {
    match (&failed, told) {
        (DictionaryError::Budget(refused), Some(told)) if told.likely() => {
            let short = refused.needed.saturating_sub(refused.available);
            let sure = Collected {
                failed_below: accountant.available().saturating_add(short),
                ..told.sure()
            };
            if tell(source, &sure, accountant)? {
                Ok(sure)
            } else {
                Err(failed)
            }
        }
        _ => Err(failed),
    }
}

/// What the read of an input found of its distinct keys, before their dictionary is
/// built ([`KeySource::collected`]): their count and lengths, and the dictionary's form.
#[derive(Clone, Copy, Debug)]
pub struct Collected {
    pub(super) keys: u64,
    pub(super) lengths: KeyLengths,
    /// Every key read, as often as it was: a bound that holds whatever the keys.
    pub(super) read: KeyLengths,
    /// Whether `keys` and `lengths` are a sketch's likelihood bound.
    pub(super) bound: bool,
    /// Whether the sketch agreed with the sample ([`KeySketch::agrees`]).
    pub(super) agrees: bool,
    /// Whether the keys of a hashed form are counted wherever they may fall, not where
    /// their hashes likely put them.
    pub(super) anywhere: bool,
    /// A room the passes failed in, with what the reservation refused there lacked: they
    /// need at least this.
    pub(super) failed_below: u64,
    pub(super) form: Form,
}

/// The form of a dictionary whose keys are collected.
#[derive(Clone, Copy, Debug)]
pub(super) enum Form {
    /// Integer keys the bitmap holds, the largest `largest`: kept as a rank bitmap where
    /// the dense rule keeps it, else hashed, its passes sized by `sample`. Their set
    /// holds `held`.
    Dense {
        largest: Option<u32>,
        held: Held,
        sample: Sampled,
    },
    /// Hashed, its passes sized by `sample`.
    Hashed { sample: Sampled },
}

/// What the set of integer keys holds, as it is known.
#[derive(Clone, Copy, Debug)]
pub(super) enum Held {
    /// The set, which counted its keys.
    Set(SetBytes),
    /// The budget refused the set while the keys were read, and they were read again
    /// into a set that counts: what the set of them holds, their count a sketch's.
    Counted(SetBytes),
    /// The budget refused that set too: what that many keys can take at the most
    /// ([`DenseBits::bytes_at_most`]).
    AtMost,
}

impl Collected {
    /// The figures of the keys read, `read`, in the hashed form, when the
    /// sample was not made.
    pub(crate) fn of_read(read: KeyLengths) -> Self {
        Self {
            keys: read.keys(),
            lengths: read,
            read,
            bound: false,
            agrees: true,
            anywhere: false,
            failed_below: 0,
            form: Form::Hashed {
                sample: Sampled::Unknown,
            },
        }
    }

    /// The distinct keys: exact from the bitmap of integer keys, or while the sketch
    /// keeps them all; else a likelihood bound, four standard deviations above for keys
    /// chosen with no regard to the hash; or every key read ([`sure`](Self::sure)).
    #[must_use]
    pub fn keys(&self) -> u64 {
        self.keys
    }

    /// Whether what is planned from these figures rests on the keys' hashes: their
    /// count where it is a sketch's bound, and where the passes of the hashed form put
    /// them. Keys chosen against the hash can break it; [`sure`](Self::sure) gives what
    /// holds whatever the keys. A bitmap that is kept rests on no hash.
    #[must_use]
    pub fn likely(&self) -> bool {
        let hashed = match self.form {
            Form::Dense { largest, held, .. } => {
                !matches!(held, Held::Set(_)) || !dense_enough(self.keys, largest)
            }
            Form::Hashed { .. } => true,
        };
        hashed && !self.anywhere
    }

    /// These keys, of a hashed form, as keys that the bitmap of integer keys holds, the
    /// largest `largest`, which the budget refused while they were read: the form they
    /// take in a budget that holds it, their set holding `counted` when it was counted.
    pub(super) fn in_bitmap(&self, largest: u32, counted: Option<SetBytes>) -> Self {
        let sample = match self.form {
            Form::Dense { sample, .. } | Form::Hashed { sample } => sample,
        };
        Self {
            form: Form::Dense {
                largest: Some(largest),
                held: counted.map_or(Held::AtMost, Held::Counted),
                sample,
            },
            ..*self
        }
    }

    /// The same keys counted by what holds whatever they are: every key read, as often
    /// as it was, where a sketch counted them, and wherever their hashes put them. A
    /// bitmap's keys are exact.
    #[must_use]
    pub fn sure(&self) -> Self {
        Self {
            keys: if self.bound {
                self.read.keys()
            } else {
                self.keys
            },
            lengths: if self.bound { self.read } else { self.lengths },
            bound: false,
            anywhere: true,
            ..*self
        }
    }

    /// The keys of a hashed form counted as `keys` keys of `lengths`, exact counts of
    /// every key that bound them too; a sketch's exact figures may be lower. A bitmap's
    /// keys are exact.
    pub(crate) fn with(&self, keys: u64, lengths: KeyLengths) -> Self {
        match self.form {
            Form::Dense { .. } => *self,
            Form::Hashed { .. } => Self {
                keys: if self.bound {
                    keys
                } else {
                    keys.min(self.keys)
                },
                lengths,
                bound: false,
                ..*self
            },
        }
    }

    /// What the files of its scratch hold, when those of its read hold `runs` bytes now.
    /// Where the dense rule may keep the bitmap or not, the more of the two forms.
    pub(crate) fn stored(&self, runs: u64) -> Stored {
        let hashed = |integers, runs| {
            let lengths = if integers {
                KeyLengths::uniform(self.keys, 8)
            } else {
                self.lengths
            };
            let resident = hashed_resident(self.keys, None);
            Stored::hashed(&lengths, resident, integers, runs)
        };
        let Form::Dense { largest, held, .. } = self.form else {
            return hashed(false, Some(runs));
        };
        let bitmap = RankBitmap::bytes(DenseBits::words_through(largest.unwrap_or(0)));
        let bitmap = Stored::bitmap(bitmap);
        match (dense_enough(self.keys, largest), held) {
            (true, Held::Set(_)) => bitmap,
            (true, _) => {
                let hashed = hashed(true, None);
                Stored {
                    building: bitmap.building.max(hashed.building),
                    built: bitmap.built.max(hashed.built),
                }
            }
            (false, _) => hashed(true, None),
        }
    }

    /// [`stored`](Self::stored), for any budget in which the keys are read on `workers`
    /// workers, whatever each of them then reads and spills.
    pub(crate) fn stored_again(&self, workers: u64) -> Stored {
        match self.form {
            Form::Dense { .. } => self.stored(0),
            Form::Hashed { .. } => {
                let resident = hashed_resident(self.keys, None);
                Stored::reading(&self.lengths, resident, &self.read, workers)
            }
        }
    }

    /// What the dictionary holds once built, and what building it needs at the least:
    /// while the keys are read, and from there, the keys collected, no less than a room
    /// the passes failed in. Keys counted without their bitmap are counted at the most:
    /// where the dense rule keeps the bitmap for that many, it may not for the keys
    /// there are, and both forms are counted. The blocks of the passes are rounded as
    /// `rounding` says.
    pub(crate) fn needs(&self, rounding: Rounding) -> (u64, Working) {
        let keys = self.keys;
        let hashed = |lengths: &KeyLengths, sample: Sampled| {
            (
                hashed_resident(keys, sample.bits()),
                hashed_least(lengths, sample, self.anywhere, rounding),
            )
        };
        let (resident, working) = match self.form {
            Form::Dense {
                largest,
                held,
                sample,
            } => {
                let max = largest.unwrap_or(0);
                let counted = matches!(held, Held::Set(_));
                let held = match held {
                    Held::Set(held) | Held::Counted(held) => held,
                    Held::AtMost => SetBytes::at_most(DenseBits::bytes_at_most(keys, max)),
                };
                let kept = (
                    RankBitmap::bytes(DenseBits::words_through(max)),
                    bitmap_least(held, max),
                );
                let (resident, passes) = hashed(&KeyLengths::uniform(keys, 8), sample);
                let rehashed = (resident, passes.after(kept.1.collecting, held));
                match (dense_enough(keys, largest), counted) {
                    (true, true) => kept,
                    (true, false) => (
                        kept.0.max(rehashed.0),
                        Working {
                            building: kept.1.building.max(rehashed.1.building),
                            ..kept.1
                        },
                    ),
                    (false, _) => rehashed,
                }
            }
            Form::Hashed { sample } => hashed(&self.lengths, sample),
        };
        let building = working.building.max(self.failed_below);
        (
            resident,
            Working {
                building,
                ..working
            },
        )
    }
}

/// The keys at or above which the bitmap of integer keys ends, for an input of at most
/// `max_keys` distinct keys ([`BuildOptions::max_keys`]): such a key can only end in the
/// hashed form.
pub(crate) fn bitmap_limit(max_keys: Option<u64>) -> u64 {
    max_keys.map_or(u64::MAX, |keys| keys.saturating_mul(DENSE_BITS_PER_KEY))
}

/// The dense rule: a bitmap of `max + 1` bits for `n` keys is kept only when it takes
/// at most [`DENSE_BITS_PER_KEY`] bits per key.
pub(crate) fn dense_enough(n: u64, max: Option<u32>) -> bool {
    max.is_none_or(|m| u64::from(m) < DENSE_BITS_PER_KEY.saturating_mul(n))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use everygraph_core::rng::mix64;
    use everygraph_core::{ByteSource, InsufficientBudget, MemoryKind, Pages};
    use proptest::prelude::*;

    use super::super::{Collector, lock};
    use super::*;
    use crate::ids::kind::{IdColumnType, Key, KeyKind, Keys};
    use crate::ids::scratch::Scatter;
    use crate::ids::set::SectionWriters;
    use crate::ids::{Batches, BuildOptions, MemoryScratch};

    impl Passes<'_> {
        /// The most the passes hold when they start with `room` bytes free: the build takes
        /// its tasks from what the sample leaves of it.
        fn needs(&self, room: u64) -> u64 {
            self.held(self.split(task_bytes(room.saturating_sub(self.sample_bytes()))))
        }
    }

    /// The keys that a worker likely spills are near those that a table spills which takes the same
    /// keys one by one, and is emptied when it is full: where it never is, where it is again and
    /// again, and where each key comes ten times in a row, which a sample shows. The source of truth
    /// is that table. It fails when a key that comes back is always or never spilled again, or when
    /// a sample longer than what a table holds says how often a table sees a key.
    #[test]
    fn the_keys_likely_spilled_are_near_those_that_a_table_spills() {
        const KEYS: u64 = 20_000;
        let random = |i: u64| mix64(i.wrapping_mul(0x9e37_79b9_7f4a_7c15)) % KEYS;
        for (read, held, in_a_row, sampled) in [
            (30_000, KEYS, 1, 5_000),
            (30_000, KEYS, 1, 120_000),
            (300_000, 2_000, 1, 1_000),
            (300_000, 2_000, 1, 120_000),
            (300_000, 15_000, 1, 1_000),
            (150_000, KEYS, 10, 10_000),
            (150_000, 5_000, 10, 10_000),
        ] {
            let mut table = std::collections::HashSet::new();
            let mut spilled = 0;
            for i in 0..read {
                table.insert(random(i / in_a_row));
                if table.len() as u64 == held && held < KEYS {
                    spilled += held;
                    table.clear();
                }
            }
            spilled += table.len() as u64;
            let seen: std::collections::HashSet<_> =
                (0..sampled).map(|i| random(i / in_a_row)).collect();
            let likely = likely_spilled(KEYS, read, held, (seen.len() as u64, sampled));
            // One that comes in a row can also come later: that is not counted.
            let near = spilled - spilled / 8..=spilled + spilled / if in_a_row > 1 { 2 } else { 8 };
            assert!(
                near.contains(&likely),
                "{read} keys, {held} held, {in_a_row} in a row: {likely} of {spilled}"
            );
        }
    }

    /// A few groups of keys of one length each: 1 to 3,000,000 keys of 1 to 65,536
    /// bytes.
    fn groups() -> impl Strategy<Value = Vec<(u64, u64)>> {
        let keys = prop_oneof![1_u64..300, 300_u64..100_000, 100_000_u64..3_000_000];
        let len = prop_oneof![1_u64..16, 16_u64..1_000, 1_000_u64..=65_536];
        proptest::collection::vec((keys, len), 1..5)
    }

    fn grouped(groups: &[(u64, u64)]) -> KeyLengths {
        let mut lengths = KeyLengths::default();
        for &(keys, len) in groups {
            lengths.merge(&KeyLengths::uniform(keys, len));
        }
        lengths
    }

    /// The lengths of a few groups of keys of one length each ([`groups`]).
    fn lengths() -> impl Strategy<Value = KeyLengths> {
        groups().prop_map(|groups| grouped(&groups))
    }

    /// A sample of up to 4,000 keys of up to 3,000 bytes each: one the keys' hashes may
    /// give, or not.
    fn sample() -> impl Strategy<Value = Sampled> {
        (0_u64..4_000, 1_u64..3_000).prop_map(|(keys, key)| Sampled::Keys {
            keys,
            bytes: keys * key,
        })
    }

    fn sampled() -> impl Strategy<Value = Sampled> {
        prop_oneof![
            Just(Sampled::Unknown),
            (0_u32..=16).prop_map(Sampled::Parts),
            sample()
        ]
    }

    /// No rounding, or pages of 4 KiB to 64 KiB from the native backend's threshold.
    fn roundings() -> impl Strategy<Value = Rounding> {
        prop_oneof![
            Just(Rounding::NONE),
            (12_u32..=16).prop_map(|bits| Rounding {
                from: 128 << 10,
                page: 1 << bits,
            }),
        ]
    }

    /// A source of no keys that records what it is told of them.
    struct Told(Mutex<Vec<Collected>>);

    impl KeySource for Told {
        fn column(&self) -> IdColumnType {
            IdColumnType::Utf8
        }

        fn chunks(&self) -> usize {
            0
        }

        fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
            lock(&self.0).push(*keys);
            Ok(())
        }

        fn read_chunk(&self, _: usize, _: &mut Batches<'_>) -> Result<(), DictionaryError> {
            Ok(())
        }
    }

    /// A build that fails on its budget is told to need more than the room it failed
    /// in, what it held of it and what it was refused, also where the figures that hold
    /// whatever the keys fit that room: 10 keys, refused 5,000 bytes of which 1,000
    /// were free, in a room of 1 GiB.
    #[test]
    fn a_build_that_failed_needs_more_than_the_room_it_failed_in() {
        let room = 1 << 30;
        let budget = everygraph_core::Budget::new(room);
        let told = Collected::of_read(KeyLengths::uniform(10, 8));
        assert!(told.sure().needs(Rounding::NONE).1.building < room);
        let source = Told(Mutex::new(Vec::new()));
        let refused = InsufficientBudget::new("a pass", 5_000, 1_000);
        let failed = replanned(&source, Some(&told), refused.into(), &budget);
        assert!(matches!(failed, Err(DictionaryError::Budget(e)) if e.purpose == "a pass"));
        let again = lock(&source.0);
        assert_eq!(again.len(), 1);
        assert!(!again[0].likely());
        assert_eq!(again[0].needs(Rounding::NONE).1.building, room + 4_000);
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(256))]

        /// The passes fit in every room from their least, and not a byte below it: the
        /// least itself, rooms any distance above it, and the rooms where the tasks grow
        /// enough for phase C to take one bucket fewer, on both sides: the passes may fit
        /// a room and not a larger one.
        #[test]
        fn the_passes_fit_in_every_room_from_their_least(
            lengths in lengths(),
            sample in sampled(),
            anywhere in any::<bool>(),
            rounding in roundings(),
            above in proptest::collection::vec((0_u32..37, any::<u64>()), 24),
        ) {
            let passes = Passes::new(&lengths, sample, anywhere, rounding);
            let least = passes.least();
            let held = passes.sample_bytes();
            let records = (passes.sampled.0 << SAMPLE_BITS) * (20 + passes.key.0) * 3;
            let steps = (1..48).map(|buckets| held + 8 * records.div_ceil(buckets));
            let rooms = above
                .iter()
                .map(|&(bits, more)| least + (more & ((1 << bits) - 1)))
                .chain(steps.flat_map(|room| [room.saturating_sub(1), room, room + 8]))
                .chain([least, u64::MAX]);
            for room in rooms.filter(|&room| room >= least) {
                let needs = passes.needs(room);
                prop_assert!(needs <= room, "least {}: {} in {}", least, needs, room);
            }
            // The least is the top of the last range of rooms that do not fit.
            let below = least.saturating_sub(1);
            prop_assert!(least == 0 || passes.needs(below) > below, "least {}", least);
        }

        /// More keys, and longer ones, never need less, the sample given: in every room,
        /// and at the least. A plan from bounds of the keys is then no lower than the
        /// plan from the keys themselves. Some keys of each group are made longer, by a
        /// byte to 65,535, and more keys are added.
        #[test]
        fn more_keys_need_no_less_with_the_same_sample(
            groups in groups(),
            more in lengths(),
            sample in sample(),
            anywhere in any::<bool>(),
            rounding in roundings(),
            rooms in proptest::collection::vec((20_u32..37, any::<u64>()), 16),
            longer in proptest::collection::vec(
                (any::<u64>(), prop_oneof![1_u64..16, 16_u64..1_000, 1_000_u64..65_536]),
                4,
            ),
        ) {
            let mut larger = KeyLengths::default();
            for (&(keys, len), &(some, by)) in groups.iter().zip(&longer) {
                let made = some % (keys + 1);
                larger.merge(&KeyLengths::uniform(keys - made, len));
                larger.merge(&KeyLengths::uniform(made, (len + by).min(1 << 16)));
            }
            for &(keys, len) in groups.iter().skip(longer.len()) {
                larger.merge(&KeyLengths::uniform(keys, len));
            }
            larger.merge(&more);
            let plan = (sample, anywhere, rounding);
            needs_no_less(&grouped(&groups), &larger, plan, &rooms)?;
        }
    }

    /// `many`, the keys of `few` with more keys or longer ones, needs no less in any of
    /// `rooms` (each its bits and a value), nor at its least, both planned alike.
    fn needs_no_less(
        few: &KeyLengths,
        many: &KeyLengths,
        (sample, anywhere, rounding): (Sampled, bool, Rounding),
        rooms: &[(u32, u64)],
    ) -> Result<(), TestCaseError> {
        let (few, many) = (
            Passes::new(few, sample, anywhere, rounding),
            Passes::new(many, sample, anywhere, rounding),
        );
        prop_assert!(
            few.least() <= many.least(),
            "{} {}",
            few.least(),
            many.least()
        );
        for &(bits, room) in rooms {
            let room = room & ((1 << bits) - 1);
            prop_assert!(few.needs(room) <= many.needs(room), "in {}", room);
        }
        Ok(())
    }

    /// 50,000 distinct keys, read once.
    struct Many;

    impl KeySource for Many {
        fn column(&self) -> IdColumnType {
            IdColumnType::Utf8
        }

        fn chunks(&self) -> usize {
            1
        }

        fn read_chunk(&self, _: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
            let text: String = (0..50_000).map(|i| format!("{i:09}")).collect();
            let ends: Vec<_> = (1..=50_000).map(|i| 9 * i).collect();
            let keys = Keys::Bytes {
                bytes: text.as_bytes(),
                first: 0,
                ends: &ends,
            };
            f(0, &[keys])
        }
    }

    /// A budget that records the largest reservation of phase D's ranges.
    struct Ranges {
        budget: everygraph_core::Budget,
        largest: AtomicU64,
    }

    impl MemoryAccountant for Ranges {
        fn try_reserve(
            &self,
            purpose: &'static str,
            kind: MemoryKind,
            bytes: u64,
        ) -> Result<(), InsufficientBudget> {
            if purpose == "id dictionary scatter" {
                self.largest.fetch_max(bytes, Ordering::Relaxed);
            }
            self.budget.try_reserve(purpose, kind, bytes)
        }

        fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
            self.budget.release(purpose, kind, bytes);
        }

        fn available(&self) -> u64 {
            self.budget.available()
        }

        fn pages(&self) -> Pages {
            self.budget.pages()
        }
    }

    /// Phase D places 50,000 keys in one range, whose records and ids are blocks above the
    /// native backend's 128 KiB: with 64 KiB pages the scatter reserves the range 120,896
    /// bytes above their sizes, and the plan's range holds that reservation.
    #[test]
    fn the_plan_holds_a_range_of_phase_d_as_its_pages_round_it() {
        static PAGES: Pages = Pages::HEAP.with_rounding(|| Rounding {
            from: 128 << 10,
            page: 64 << 10,
        });
        let rounding = PAGES.rounding();
        let ranges = Ranges {
            budget: everygraph_core::Budget::unlimited().with_pages(PAGES),
            largest: AtomicU64::new(0),
        };
        let options = BuildOptions {
            kind: Some(KeyKind::Bytes),
            ..BuildOptions::default()
        };
        let built = super::super::build_set(&Many, &options, &ranges, &MemoryScratch);
        assert_eq!(built.unwrap().set.len(), 50_000);
        let (keys, records) = (50_000, 50_000 * 8);
        let measured = ranges.largest.into_inner();
        assert_eq!(
            measured,
            placing(Some(4), records, keys, Rounding::NONE) + 120_896
        );
        let lengths = KeyLengths::uniform(keys, 9);
        let plan = Passes::new(&lengths, Sampled::Unknown, false, rounding);
        assert!(plan.range(keys) >= measured, "{}", plan.range(keys));
    }

    /// Phase C holds the write buffers of a scatter of 192 ranges and of the sections,
    /// with their entries in the lists, as they reserve them.
    #[test]
    fn the_plan_holds_the_write_buffers_of_the_ranges_and_the_sections() {
        let budget = everygraph_core::Budget::unlimited();
        let scatter = Scatter::new(&MemoryScratch, &budget, 3 << 18, Some(4), 8, 1).unwrap();
        let ranges = widen(scatter.range_count());
        assert_eq!(ranges, 192);
        let sections = SectionWriters::new(&MemoryScratch, &budget, None);
        assert!(sections.is_ok());
        assert!(writers(ranges) >= budget.used(), "{}", budget.used());
    }

    /// The runs of a collector whose workers have their bases alone, so that every table is
    /// spilled at its smallest, are within `runs_bytes`: 64 workers that end with a few keys
    /// each, one worker whose tables are full of keys, and one whose tables are full of
    /// bytes. The indexes of the runs are most of what they take: a bound without them, or
    /// with the last run of one worker alone, is below.
    #[test]
    fn the_runs_of_a_collector_are_within_their_bound() {
        for (workers, keys, len) in [(64, 1_000, 12), (1, 200_000, 12), (1, 1_000, 17_000)] {
            let budget = everygraph_core::Budget::new(workers * SKETCHED_BASE);
            let options = BuildOptions::default();
            let kind = (IdColumnType::Utf8, KeyKind::Bytes);
            let collector = Collector::new(kind.0, kind.1, &options, &budget, &MemoryScratch);
            let collector = collector.unwrap();
            let mut lent: Vec<_> = (0..workers).map(|_| collector.worker().unwrap()).collect();
            let mut read = KeyLengths::default();
            for i in 0..keys {
                let worker = &mut lent[usize::try_from(i % workers).unwrap()];
                let key = format!("{i:0>len$}");
                worker.add(i, Key::Bytes(key.as_bytes())).unwrap();
                read.add(widen(key.len()));
            }
            drop(lent);
            // The end of the pass takes more than the bases.
            budget.raise_to(1 << 30);
            let runs = collector.finish().unwrap().runs;
            let taken: u64 = runs.iter().map(|runs| runs.source.len()).sum();
            let bound = runs_bytes(&read, smallest_runs(&read) + workers);
            assert!(taken <= bound, "{taken} above {bound}: {workers} workers");
        }
    }

    /// A key made longer by a byte moves to the next bin of lengths, and the bin it
    /// leaves holds shorter keys: the passes still need no less.
    #[test]
    fn a_key_made_longer_by_a_byte_needs_no_less() {
        let lengths = |last| grouped(&[(100_000, 32_768), (1, last)]);
        let sample = Sampled::Keys {
            keys: 98,
            bytes: 98 * 32_768,
        };
        let rooms: Vec<_> = (20..37).map(|bits| (bits, u64::MAX)).collect();
        for anywhere in [false, true] {
            let plan = (sample, anywhere, Rounding::NONE);
            needs_no_less(&lengths(65_535), &lengths(65_536), plan, &rooms).unwrap();
        }
    }
}
