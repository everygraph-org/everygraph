// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The phases that make a dictionary of the distinct keys ([`Distinct::build`]).

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use everygraph_core::le::{u32_at, u64_at};
use everygraph_core::{ByteSource, MemoryAccountant, Pages, Rounding, par, usize_of, widen};

use super::collect::Collector;
use super::forms::{self, Held as Term, Pass, Stage};
use super::needs::{
    Collected, Form, Held, Sampled, dense_enough, hash_function_lists, order_buckets, sampled_key,
    task_bytes,
};
use super::runs::{Runs, Sample, for_each_record};
use super::{
    BUCKET_SMALL, BuildOptions, HASH_FUNCTION, InvalidKeys, READ_WINDOW, SAMPLE_BITS, ceil_sqrt,
    lock, refused,
};
use crate::ids::dense::{DenseBits, PURPOSE as BITMAP, RankBitmap, Settled};
use crate::ids::hash::{FINE, FINE_BITS, KeyHash, index, top_bits};
use crate::ids::kind::{IdColumnType, KeyKind, Lowercase, dense_base};
use crate::ids::lengths::{KeyLengths, KeySketch};
use crate::ids::mphf::{Mphf, Part, PartError, build_part, part_bits_for};
use crate::ids::scratch::{
    Buf, Reservation, Scatter, Scratch, Spill, buf, filled, in_rounds, read_all, round_entry,
};
use crate::ids::set::{Header, Repr, SectionWriters, Set};
use crate::ids::table::{Credit, Inserted, KeyTable};
use crate::ids::{DictionaryError, IdOrder, check_node_count};
use everygraph_core::stage::fault;

/// The bytes of an id, the payload of a record of phase D.
const ID: usize = size_of::<u32>();

/// The distinct keys of an input, spilled; [`Distinct::build`] turns them into a
/// dictionary.
pub struct Distinct<'a, Sc: Scratch> {
    pub(super) column: IdColumnType,
    pub(super) kind: KeyKind,
    pub(super) order: IdOrder,
    pub(super) seed: u64,
    pub(super) accountant: &'a dyn MemoryAccountant,
    pub(super) stage: Stage<'a>,
    pub(super) scratch: &'a Sc,
    /// The runs of each worker that spilled.
    pub(super) runs: Vec<Runs<Sc::Source>>,
    pub(super) sample: Sample,
    pub(super) _sample_memory: Reservation<'a>,
    /// The sketch of the distinct keys and its memory, until the build begins.
    pub(super) sketch: (KeySketch, Reservation<'a>),
    pub(super) dense: Option<Settled<'a>>,
    pub(super) invalid: InvalidKeys,
    /// [`Built::lowered`](super::Built::lowered).
    pub(super) lowered: bool,
    /// The forms of the keys in lowercase, of text of other forms too.
    pub(super) lowercase: Lowercase,
    /// The forms that every key of a column has.
    pub(super) of_whole_columns: Lowercase,
}

impl<Sc: Scratch> std::fmt::Debug for Distinct<'_, Sc> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Distinct")
            .field("kind", &self.kind)
            .field("run files", &self.runs.len())
            .field("invalid", &self.invalid.count)
            .finish_non_exhaustive()
    }
}

/// A record of phase C: a distinct key, where its slot is, and its first position.
pub(super) struct Located<'r> {
    pos: u64,
    unit: u32,
    local: u32,
    key: &'r [u8],
}

/// The bytes before the key in a phase-C record: the position (unless the order is by
/// key), the unit, the local slot, and the key length for variable-width keys.
pub(super) fn located_header(order: IdOrder, width: Option<usize>) -> usize {
    usize::from(order != IdOrder::SortedKey) * 8 + 8 + usize::from(width.is_none()) * 4
}

impl<'a, Sc: Scratch> Distinct<'a, Sc> {
    /// The keys that were invalid rows.
    #[must_use]
    pub fn invalid(&self) -> &InvalidKeys {
        &self.invalid
    }

    /// What the read found of the distinct keys: their count and lengths, exact from
    /// the bitmap of integer keys, else from a sketch of the keys read, exact or a
    /// likelihood bound, and the form the dictionary takes.
    #[must_use]
    pub fn collected(&self) -> Collected {
        if let Some(dense) = &self.dense {
            let (keys, largest) = dense.count_and_max();
            let lengths = KeyLengths::uniform(keys, 8);
            // The sample of the hashed form the keys take where the dense rule does not
            // keep the bitmap.
            let sample = if dense_enough(keys, largest) {
                Sampled::Unknown
            } else {
                let keys = sampled(dense, dense_base(self.column), self.seed);
                Sampled::Keys {
                    keys,
                    bytes: 8 * keys,
                }
            };
            return Collected {
                keys,
                lengths,
                read: lengths,
                bound: false,
                agrees: true,
                anywhere: false,
                failed_below: 0,
                form: Form::Dense {
                    largest,
                    held: Held::Set(dense.held()),
                    sample,
                },
            };
        }
        let sketch = &self.sketch.0;
        let (keys, lengths) = sketch.distinct();
        let mut sampled = KeyLengths::default();
        for item in &self.sample.items {
            sampled.add(widen(item.3));
        }
        Collected {
            keys,
            lengths,
            read: sketch.read(),
            bound: !sketch.kept_all(),
            agrees: sketch.agrees(&sampled, 1 << SAMPLE_BITS),
            anywhere: false,
            failed_below: 0,
            form: Form::Hashed {
                sample: Sampled::Keys {
                    keys: sampled.keys(),
                    bytes: sampled.bytes(),
                },
            },
        }
    }

    /// The runs that the workers spilled, counted from their indexes in the scratch.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn spilled_runs(&self) -> Result<u64, DictionaryError> {
        let mut runs = 0;
        for worker in &self.runs {
            worker.for_each_span(0, 0, |_, _| {
                runs += 1;
                Ok(())
            })?;
        }
        Ok(runs)
    }

    /// Builds the dictionary.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::TooManyNodes`] at 2^32 distinct keys;
    /// [`DictionaryError::HashCollision`] if two keys share their 128-bit hash,
    /// [`DictionaryError::Unsolvable`] if a part cannot be solved and
    /// [`DictionaryError::Uneven`] if a unit holds far more than its share (retry with
    /// another seed in each case); budget, read and scratch errors.
    pub fn build(mut self) -> Result<Set<'a, Sc::Source>, DictionaryError> {
        self.sketch.0 = KeySketch::default();
        self.sketch.1.shrink_to(0);
        if self.dense.is_some() {
            self.build_dense()
        } else {
            self.build_hashed()
        }
    }

    fn build_hashed(mut self) -> Result<Set<'a, Sc::Source>, DictionaryError> {
        let width = self.kind.width();
        let sampled = widen(self.sample.items.len());
        let estimate = sampled << SAMPLE_BITS;
        let part_bits = part_bits_for(estimate);
        let unit_bits = part_bits.min(FINE_BITS);
        let units = 1_usize << unit_bits;
        let fine_per_unit = FINE >> unit_bits;
        // On the stack: nothing is reserved yet.
        let mut unit_sampled = [0_u64; FINE];
        for (h, ..) in &self.sample.items {
            unit_sampled[top_bits(h.hi, unit_bits)] += 1 << SAMPLE_BITS;
        }
        // A unit's keys follow their hashes, and the budget is planned for each unit's
        // share four standard deviations above its mean: a sample that puts a unit four
        // standard deviations above its share of the sample (a binomial count), as
        // crafted keys can, is hashed again with the next seed, before anything is made
        // for the phases.
        let mean = sampled.div_ceil(widen(units));
        let share = (mean + 4 * ceil_sqrt(mean - mean / widen(units)) + 4) << SAMPLE_BITS;
        if unit_sampled[..units].iter().any(|&keys| keys > share) {
            return Err(DictionaryError::Uneven);
        }
        // Every phase splits its work into tasks of about this many bytes; the split
        // follows the budget and never changes the result.
        let task_bytes = task_bytes(self.accountant.available());
        let avg_key = sampled_key(sampled, widen(self.sample.arena.len()));

        // Phase C's buckets: ranges of the order value, cut at quantiles of the sample.
        let buckets = order_buckets(sampled, avg_key, task_bytes);
        // Each bucket's write buffer, and its entries in the vectors of the phases.
        const {
            let lists = size_of::<Spill<Sc::Writer>>() + size_of::<Sc::Source>();
            assert!(lists + size_of::<Splitter<'_>>() + 3 * 8 <= BUCKET_SMALL);
        }
        self.stage.enter(Pass::Solve);
        let at = |term| *self.stage.at(term);
        const BUFFERS: &str = "id dictionary write buffers";
        let buffers = Reservation::new(at(Term::Buckets), BUFFERS, forms::buffers(buckets))?;
        let entries = forms::entries(buckets) / if fault(3) { 2 } else { 1 };
        let _lists = Reservation::new(at(Term::Lists), BUFFERS, entries)?;
        if fault(5) {
            drop(Reservation::new(at(Term::Lists), BUFFERS, entries)?);
        }
        let _more = (fault(2) || fault(29))
            .then(|| Reservation::new(at(Term::Function), HASH_FUNCTION, 1 << 20));
        let _more = _more.transpose()?;
        self.sample.sort(self.order);
        let splitters = self.sample.splitters(index(buckets));
        let bucket_count = splitters.len() + 1;

        // Phase B: per unit, dedupe across runs, solve the unit's parts, and send each
        // key to its phase-C bucket.
        // The hash function stays in memory with the dictionary: each task reserves
        // what its parts hold and hands the reservation over with them. Its lists are
        // reserved here: the parts and the start of each part's slots, and the first id
        // of each unit until phase C ends.
        let parts = 1_usize << part_bits;
        let unit_bases = forms::unit_bases(widen(units));
        let lists = hash_function_lists(widen(parts)) + unit_bases;
        let mut resident = Reservation::new(at(Term::Function), HASH_FUNCTION, lists)?;
        let mut mphf = Mphf::with_parts(part_bits, parts);
        let mut unit_base: Vec<u32> = Vec::with_capacity(units + 1);
        let mut total = 0_u64;
        let mut bucket_spills = Vec::with_capacity(bucket_count);
        for _ in 0..bucket_count {
            bucket_spills.push(Spill::new(self.scratch, "id dictionary order bucket")?);
        }
        let mut bucket_counts = vec![0_u64; bucket_count];
        in_rounds(
            at(Term::Function),
            HASH_FUNCTION,
            units,
            // A guess, the task reserves what it really needs as it goes: the unit's
            // share of the sampled keys, at the memory per key the task needs, and no
            // more than the budget has left, so that a lone task needs only what it uses.
            |u| {
                (unit_sampled[u] * (100 + 2 * avg_key) + (1 << 16))
                    .min(at(Term::Function).available())
            },
            |u, grant| self.unit_task(u, fine_per_unit, part_bits, unit_bits, &splitters, grant),
            |_, out: UnitOut<'a>| {
                unit_base.push(u32::try_from(total).map_err(|_| super::too_many_nodes(total))?);
                total += u64::from(out.n);
                check_node_count(total)?;
                for p in out.parts {
                    mphf.push(p);
                }
                resident.absorb(out.resident);
                for (r, bytes) in out.buckets.iter().enumerate() {
                    bucket_spills[r].write(bytes)?;
                    bucket_counts[r] += out.counts[r];
                }
                Ok(())
            },
        )?;
        drop(self.runs);
        unit_base.push(u32::try_from(total).map_err(|_| super::too_many_nodes(total))?);
        let n = total;

        // Given back before those of the ranges are made, but where the order is that of `dev`.
        let as_dev = std::env::var_os("LAB_1226_AS_DEV").is_some();
        let mut buffers = Some(buffers);
        let mut bucket_sources = Vec::with_capacity(bucket_count);
        for spill in bucket_spills {
            bucket_sources.push(spill.seal(self.scratch)?);
        }
        buffers.take_if(|_| !as_dev);

        // Phase C: per bucket, sort by order value and assign ids; write the arrays that
        // are in id order, and send each (slot, …) to phase D's scatter.
        if !fault(6) {
            self.stage.enter(Pass::Sort);
        }
        let mut scatter = Scatter::new(
            self.scratch,
            at(Term::Writers),
            n,
            Some(ID),
            8 + avg_key,
            task_bytes / 3,
        )?;
        let mut out = SectionWriters::new(self.scratch, at(Term::Writers), width)?;
        drop(buffers);
        let mut bucket_base = Vec::with_capacity(bucket_count);
        let mut acc = 0_u64;
        for c in &bucket_counts {
            bucket_base.push(acc);
            acc += c;
        }
        debug_assert_eq!(acc, n);
        let order = self.order;
        let pages = self.accountant.pages();
        let (range_len, range_count) = (scatter.range_len(), scatter.range_count());
        let phase_c_bytes = |r: usize| -> u64 {
            let (bytes, count) = (bucket_sources[r].len(), bucket_counts[r]);
            let keys = bytes.saturating_sub(count * widen(located_header(order, width)));
            let lens = if width.is_none() { count } else { 0 };
            let ranges = widen(range_count);
            bucket_bytes([bytes, count, keys, lens], ranges, pages.rounding())
        };
        let mut key_offset = 0_u64;
        in_rounds(
            at(Term::Bucket),
            "id dictionary order bucket",
            bucket_count,
            phase_c_bytes,
            |r, grant| {
                let count = index(bucket_counts[r]);
                let bytes = read_all(&bucket_sources[r], pages)?;
                let mut items = parse_located(&bytes, order, width, count, pages)?;
                match order {
                    IdOrder::SortedKey => items.sort_unstable_by(|a, b| a.key.cmp(b.key)),
                    _ => items.sort_unstable_by(|a, b| (a.pos, a.key).cmp(&(b.pos, b.key))),
                }
                let slot_of = |it: &Located<'_>| unit_base[index(u64::from(it.unit))] + it.local;
                // Exact sizes of every output.
                let key_bytes: usize = items.iter().map(|it| it.key.len()).sum();
                let mut range_sizes = vec![0_usize; range_count];
                for it in &items {
                    range_sizes[index(u64::from(slot_of(it)) / range_len)] += 4 + ID;
                }
                let mut ranges = range_sizes
                    .iter()
                    .map(|&s| buf(pages, s))
                    .collect::<Result<Vec<Buf<u8>>, _>>()?;
                let mut keys = buf(pages, key_bytes)?;
                let mut lens = buf(pages, if width.is_some() { 0 } else { count })?;
                for (i, it) in items.iter().enumerate() {
                    let id = u32::try_from(bucket_base[r] + widen(i)).expect("checked below 2^32");
                    let slot = slot_of(it);
                    keys.extend_from_slice(it.key);
                    if width.is_none() {
                        lens.push(widen(it.key.len()));
                    }
                    let range = index(u64::from(slot) / range_len);
                    Scatter::<'_, Sc>::encode(
                        Some(ID),
                        slot,
                        &id.to_le_bytes(),
                        &mut ranges[range],
                    );
                }
                Ok(((keys, lens, ranges), grant))
            },
            |_, (keys, lens, ranges)| {
                if let Some(w) = out.keys.as_mut() {
                    w.write(&keys)?;
                }
                if let Some(offsets) = out.key_offsets.as_mut() {
                    for l in lens {
                        key_offset += l;
                        offsets.write(&key_offset.to_le_bytes())?;
                    }
                }
                for (range, bytes) in ranges.iter().enumerate() {
                    scatter.append(range, bytes)?;
                }
                Ok(())
            },
        )?;
        drop((bucket_sources, unit_base));
        resident.shrink_to(resident.bytes() - unit_bases);

        // Phase D: arrays in slot order.
        self.stage.enter(Pass::Place);
        let slot_to_id = out.slot_to_id.as_mut().expect("a hashed form");
        let range = if fault(7) { Term::Bucket } else { Term::Range };
        scatter.finish(self.scratch, at(range), slot_to_id, None)?;

        let header = Header {
            kind: self.kind,
            column: self.column,
            order: self.order,
            repr: Repr::Hashed,
            renumbered: false,
            n,
            hash_seed: self.seed,
            part_bits,
            parts: u32::try_from(mphf.parts.len()).expect("at most 2^16 parts"),
            lowercase: self.lowercase,
        };
        out.finish(
            self.scratch,
            header,
            Some(mphf),
            None,
            self.accountant,
            resident,
        )
    }

    fn bucket_of(splitters: &[Splitter<'_>], order: IdOrder, pos: u64, key: &[u8]) -> usize {
        match order {
            IdOrder::SortedKey => splitters.partition_point(|s| s.key <= key),
            _ => splitters.partition_point(|s| (s.pos, s.key) <= (pos, key)),
        }
    }

    fn unit_task(
        &self,
        unit: usize,
        fine_per_unit: usize,
        part_bits: u32,
        unit_bits: u32,
        splitters: &[Splitter<'_>],
        grant: Reservation<'a>,
    ) -> Result<(UnitOut<'a>, Reservation<'a>), DictionaryError> {
        let fixed = self.kind.width();
        let (a, b) = (unit * fine_per_unit, (unit + 1) * fine_per_unit);
        // Memory beyond the round's estimate is taken as the task goes; a refusal
        // defers the task to a smaller round (`in_rounds`).
        let mut credit = Credit::from_reservation(grant);
        let pages = self.accountant.pages();
        let rounding = pages.rounding();
        let mut table = KeyTable::new(pages);
        credit.require(widen(READ_WINDOW))?;
        let mut window = filled(pages, READ_WINDOW, 0_u8)?;
        for runs in &self.runs {
            runs.for_each_span(a, b, |start, len| {
                for_each_record(
                    &runs.source,
                    start,
                    len,
                    fixed,
                    &mut window,
                    |hash, pos, key| {
                        if table.insert(hash, pos, key, Some(&mut credit))? == Inserted::Full {
                            return Err(refused(self.accountant));
                        }
                        Ok(())
                    },
                )
            })?;
        }
        drop(window);
        credit.give(widen(READ_WINDOW));
        // Everything else the task holds, now that its keys are known: the solved parts, and
        // the hashes by part with the solver's working memory for the largest part, then in
        // their place the records for phase C — each allocated at its exact size.
        let parts_per_unit = 1_usize << (part_bits - unit_bits);
        let part_of = |h: KeyHash| top_bits(h.hi, part_bits) - (unit << (part_bits - unit_bits));
        let mut part_sizes = vec![0_u32; parts_per_unit];
        let mut bucket_sizes = vec![0_usize; splitters.len() + 1];
        let header = located_header(self.order, fixed);
        for e in table.entries() {
            part_sizes[part_of(e.hash)] += 1;
            let key = table.key(e);
            bucket_sizes[Self::bucket_of(splitters, self.order, e.pos, key)] += header + key.len();
        }
        let largest = part_sizes.iter().copied().max().unwrap_or(0);
        let parts_bytes: u64 = part_sizes.iter().map(|&p| Part::bytes_for(p)).sum();
        let hashes = part_sizes.iter().map(|&p| u64::from(p) * HASH);
        let hashes = hashes.map(|bytes| rounding.block(bytes)).sum();
        let records = bucket_sizes.iter().map(|&s| rounding.block(widen(s))).sum();
        let solver = Part::solver_bytes(largest, rounding);
        let (parts, buckets) = (widen(parts_per_unit), widen(bucket_sizes.len()));
        let held = [hashes, solver, records, parts_bytes];
        let bytes = forms::unit_bytes(held, parts, buckets);
        credit.require(if fault(1) || fault(28) {
            2 * bytes
        } else {
            bytes
        })?;
        let mut by_part = part_sizes
            .iter()
            .map(|&s| buf(pages, index(u64::from(s))))
            .collect::<Result<Vec<Buf<KeyHash>>, _>>()?;
        for e in table.entries() {
            by_part[part_of(e.hash)].push(e.hash);
        }
        let mut parts = Vec::with_capacity(parts_per_unit);
        let mut part_base = Vec::with_capacity(parts_per_unit);
        let mut n = 0_u32;
        for hashes in &by_part {
            let part = build_part(hashes, pages).map_err(|e| match e {
                PartError::Collision => DictionaryError::HashCollision,
                PartError::Unsolvable => DictionaryError::Unsolvable,
                PartError::NoMemory(e) => e.into(),
            })?;
            part_base.push(n);
            n += part.n;
            parts.push(part);
        }
        drop(by_part);
        let mut buckets = bucket_sizes
            .iter()
            .map(|&s| buf(pages, s))
            .collect::<Result<Vec<Buf<u8>>, _>>()?;
        let mut counts = vec![0_u64; splitters.len() + 1];
        let unit_u32 = u32::try_from(unit).expect("at most 2^10 units");
        for e in table.entries() {
            let p = part_of(e.hash);
            let local = part_base[p] + parts[p].eval(e.hash);
            let key = table.key(e);
            let r = Self::bucket_of(splitters, self.order, e.pos, key);
            let out = &mut buckets[r];
            if self.order != IdOrder::SortedKey {
                out.extend_from_slice(&e.pos.to_le_bytes());
            }
            out.extend_from_slice(&unit_u32.to_le_bytes());
            out.extend_from_slice(&local.to_le_bytes());
            if fixed.is_none() {
                out.extend_from_slice(&u32::try_from(key.len()).expect("short key").to_le_bytes());
            }
            out.extend_from_slice(key);
            counts[r] += 1;
        }
        // What the parts hold stays in memory with the dictionary: its reservation goes
        // with them. The parts themselves move to the lists of the hash function.
        let resident = credit.split_off(parts_bytes - widen(parts_per_unit * size_of::<Part>()));
        Ok((
            UnitOut {
                parts,
                n,
                buckets,
                counts,
                resident,
            },
            credit.into_reservation(),
        ))
    }

    fn build_dense(mut self) -> Result<Set<'a, Sc::Source>, DictionaryError> {
        let bits = self.dense.take().expect("dense path");
        // The rule first, from the containers in place: a sparse set is never copied
        // into a bitmap spanning its largest key.
        let (n, max) = bits.count_and_max();
        if !dense_enough(n, max) {
            return Self::rehash(
                self.column,
                self.kind,
                self.seed,
                self.accountant,
                self.scratch,
                self.invalid,
                &bits,
            );
        }
        // The rank bitmap is a copy of the containers, made while they still exist.
        let copy = Reservation::new(self.accountant, BITMAP, RankBitmap::bytes(bits.word_len()))?;
        let bitmap = RankBitmap::new(bits.into_words())?;
        let header = Header {
            kind: self.kind,
            column: self.column,
            order: IdOrder::SortedKey,
            repr: Repr::Dense,
            renumbered: false,
            n: u64::from(bitmap.len()),
            hash_seed: self.seed,
            part_bits: 0,
            parts: 0,
            lowercase: Lowercase::default(),
        };
        let out = SectionWriters::new_dense();
        out.finish(
            self.scratch,
            header,
            None,
            Some(bitmap),
            self.accountant,
            copy,
        )
    }

    /// Builds the hashed form of the keys of a bitmap.
    fn rehash(
        column: IdColumnType,
        kind: KeyKind,
        seed: u64,
        accountant: &'a dyn MemoryAccountant,
        scratch: &'a Sc,
        invalid: InvalidKeys,
        bits: &Settled<'a>,
    ) -> Result<Set<'a, Sc::Source>, DictionaryError> {
        let options = BuildOptions {
            order: IdOrder::SortedKey,
            kind: Some(kind),
            dense: false,
            hash_seed: seed,
            max_keys: None,
        };
        let collector = Collector::new(column, kind, &options, accountant, scratch)?;
        let base = dense_base(column);
        let grain = NonZeroUsize::new(64).expect("non-zero");
        // The error of the first range that failed: one slot, however many ranges.
        let failed: Mutex<Option<(usize, DictionaryError)>> = Mutex::new(None);
        par::for_each_range(DenseBits::CONTAINERS, grain, |r| {
            let start = r.start;
            let added = collector.worker().and_then(|mut worker| {
                bits.for_each_key(r, |bit| {
                    let code = base + u64::from(bit);
                    worker.add_normalized(u64::from(bit), &code.to_be_bytes())
                })
            });
            if let Err(e) = added {
                let mut failed = lock(&failed);
                if failed.as_ref().is_none_or(|(first, _)| start < *first) {
                    *failed = Some((start, e));
                }
            }
        });
        let failed = failed.into_inner().unwrap_or_else(PoisonError::into_inner);
        failed.map_or(Ok(()), |(_, e)| Err(e))?;
        let mut distinct = collector.finish()?;
        distinct.invalid = invalid;
        distinct.build()
    }
}

/// How many keys of `bits`, normalized from `base`, the sample of their hashed form with
/// `seed` holds ([`SAMPLE_BITS`]).
fn sampled(bits: &Settled<'_>, base: u64, seed: u64) -> u64 {
    let grain = NonZeroUsize::new(64).expect("non-zero");
    let sampled = AtomicU64::new(0);
    par::for_each_range(DenseBits::CONTAINERS, grain, |r| {
        let mut keys = 0;
        let counted = bits.for_each_key(r, |bit| {
            let code = base + u64::from(bit);
            let hash = KeyHash::of(&code.to_be_bytes(), seed);
            keys += u64::from(hash.lo.trailing_zeros() >= SAMPLE_BITS);
            Ok(())
        });
        debug_assert!(counted.is_ok(), "counting does not fail");
        sampled.fetch_add(keys, Ordering::Relaxed);
    });
    sampled.into_inner()
}

/// A boundary between two phase-C buckets: a key of the sample and its position.
pub(super) struct Splitter<'s> {
    pub(super) pos: u64,
    pub(super) key: &'s [u8],
}

/// What a phase-C task holds of a bucket whose records take `bytes` bytes, for `count` keys of
/// `keys` bytes in all, of which it writes `lens` lengths, and for the records of `ranges`
/// ranges of phase D: the bucket read, its records located, and what it writes, each block as
/// `rounding` counts it, with a few small lists.
pub(super) fn bucket_bytes(
    [bytes, count, keys, lens]: [u64; 4],
    ranges: u64,
    rounding: Rounding,
) -> u64 {
    let located = count * widen(size_of::<Located<'_>>());
    let placed = count * widen(4 + ID);
    let blocks = [bytes, located, keys, lens * 8].map(|bytes| rounding.block(bytes));
    blocks.iter().sum::<u64>()
        + placed
        + rounding.most_of(ranges, placed)
        + ranges * (BUF + 8)
        + (1 << 12)
}

/// The bytes of a hash that a phase-B task sorts by its part.
pub(super) const HASH: u64 = widen(size_of::<KeyHash>());
/// The list of a buffer of a phase-B task.
pub(super) const BUF: u64 = widen(size_of::<Buf<u8>>());
/// What a phase-B task lists for each phase-C bucket: its size, its buffer and its count.
pub(super) const BUCKET_LISTS: u64 = 8 + BUF + 8;
/// What a phase-B task lists for each part beside the part: its size and its first id.
pub(super) const PART_LISTS: u64 = 4 + 4;

/// What [`in_rounds`] reserves for each unit task of a round of phase B.
pub(super) const UNIT_ENTRY: usize = round_entry::<UnitOut<'static>>();

struct UnitOut<'a> {
    parts: Vec<Part>,
    n: u32,
    buckets: Vec<Buf<u8>>,
    counts: Vec<u64>,
    resident: Reservation<'a>,
}

fn parse_located(
    bytes: &[u8],
    order: IdOrder,
    width: Option<usize>,
    count: usize,
    pages: Pages,
) -> Result<Buf<Located<'_>>, DictionaryError> {
    let mut items = buf(pages, count)?;
    let mut at = 0;
    let truncated = || DictionaryError::Corrupt("truncated order bucket");
    while at < bytes.len() {
        let mut take = |n: usize| -> Result<&[u8], DictionaryError> {
            let f = bytes.get(at..at + n).ok_or_else(truncated)?;
            at += n;
            Ok(f)
        };
        let pos = if order == IdOrder::SortedKey {
            0
        } else {
            u64_at(take(8)?, 0)
        };
        let unit = u32_at(take(4)?, 0);
        let local = u32_at(take(4)?, 0);
        let len = match width {
            Some(w) => w,
            None => usize_of(u32_at(take(4)?, 0)),
        };
        let key = take(len)?;
        if items.len() == count {
            return Err(DictionaryError::Corrupt("order bucket longer than counted"));
        }
        items.push(Located {
            pos,
            unit,
            local,
            key,
        });
    }
    Ok(items)
}
