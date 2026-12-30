// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The distinct-key pass: the [`Collector`] and its [`Worker`]s.

use std::io::Write;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};

use everygraph_core::{ByteSource, InsufficientBudget, MemoryAccountant, par, usize_of, widen};

use super::forms::{Held, Pass, Stage};
use super::needs::bitmap_limit;
use super::phases::Distinct;
use super::runs::{NO_RUN, Runs, Sample, Spilled, for_each_record, sample_bytes};
use super::{
    Added, BITMAP_WORKER, BITMAP_WORKERS, BuildOptions, DISTINCT_KEYS, FLUSH_BYTES, InvalidKeys,
    KeySource, MAX_WORKERS, READ_WINDOW, RUN_INDEX, SAMPLE_BITS, SKETCH_BYTES, SKETCHED_BASE,
    SMALLEST_KEYS, SMALLEST_RUN, TABLE_BASE, WORKER_BASE, lock, refused, worker_cap,
};
use crate::ids::dense::{DenseBits, Near, SetBytes};
use crate::ids::hash::{FINE, KeyHash};
use crate::ids::kind::{
    Forms, IdColumnType, Key, KeyKind, Keys, LONGEST_ADDRESS, Lowercase, MAX_FIXED_WIDTH,
    MAX_KEY_BYTES, check_stored, dense_index, int_code,
};
use crate::ids::lengths::{KeyLengths, KeySketch};
use crate::ids::scratch::{Reservation, Scratch, Spill, buf, filled};
use crate::ids::table::{Credit, Inserted, KeyTable};
use crate::ids::{DictionaryError, IdOrder};
use everygraph_core::stage::fault;

pub(super) fn collect<Sc: Scratch>(
    source: &dyn KeySource,
    collector: &mut Collector<'_, Sc>,
) -> Result<(), DictionaryError> {
    source.begin()?;
    // A count takes its set from what the source leaves of the budget.
    if let Some(counting) = &mut collector.counting {
        counting.set = DenseBits::counting(collector.accountant).ok();
    }
    let collector = &*collector;
    let stop = AtomicBool::new(false);
    // The error of the first chunk that failed: one slot, however many chunks there are.
    let failed: Mutex<Option<(usize, DictionaryError)>> = Mutex::new(None);
    par::for_each_range(source.chunks(), NonZeroUsize::MIN, |r| {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // A thread asks for a worker with its first key, once it has what it reads in: one
        // that waits for a worker never holds what the thread of another waits for.
        let mut lent = None;
        let result = source.read_chunk(r.start, &mut |position, columns| {
            let worker = match &mut lent {
                Some(worker) => worker,
                none => none.insert(collector.worker()?),
            };
            worker.add_rows(position, columns)
        });
        if let Err(e) = result {
            stop.store(true, Ordering::Relaxed);
            let mut failed = lock(&failed);
            if failed.as_ref().is_none_or(|(chunk, _)| r.start < *chunk) {
                *failed = Some((r.start, e));
            }
        }
    });
    source.end();
    let failed = failed.into_inner().unwrap_or_else(PoisonError::into_inner);
    failed.map_or(Ok(()), |(_, e)| Err(e))
}

impl<W: Write> Pool<'_, W> {
    /// Counts out a worker that ends before the pass does, keeping its invalid keys.
    fn end(&mut self, st: &WorkerState<'_, W>) {
        self.invalid.merge(&st.invalid);
        self.created -= 1;
        self.keeping -= u64::from(st.keep.is_some());
    }
}

/// What a worker holds between its uses: its table, its memory and what it spilled.
struct WorkerState<'a, W: Write> {
    table: KeyTable,
    /// The table's memory, never below [`TABLE_BASE`].
    credit: Credit<'a>,
    /// Its part of [`Collector::rooms`]: room for the run of its table, never below
    /// [`SMALLEST_RUN`] while it takes keys.
    room: u64,
    /// What a spill needs ([`FLUSH_BYTES`]), held throughout.
    _flush: Reservation<'a>,
    /// The worker's scratch files, made when it first spills.
    spilled: Option<Spilled<W>>,
    /// The worker's sketch of its distinct keys, and its memory.
    sketch: (KeySketch, Reservation<'a>),
    invalid: InvalidKeys,
    /// The largest key read, in a count of the keys of a refused bitmap.
    largest: Option<u32>,
    /// Whether this is a worker of a bitmap beyond those the first base holds.
    beyond: bool,
    /// What such a worker keeps of the budget ([`BITMAP_WORKER`]) while it holds
    /// anything: until it ends, or gives its room for the bitmap
    /// ([`Collector::give_room`]).
    keep: Option<Reservation<'a>>,
}

struct Pool<'a, W: Write> {
    idle: Vec<WorkerState<'a, W>>,
    /// The workers that ended for lack of room for one more run ([`Worker::replace`]):
    /// their tables are empty, and the pass still has what they spilled and counted.
    retired: Vec<WorkerState<'a, W>>,
    created: u64,
    /// The most workers there can be.
    cap: u64,
    /// The first worker's base, until that worker is made.
    first: Option<Reservation<'a>>,
    /// The workers of a bitmap beyond those the first base holds that keep room
    /// ([`WorkerState::keep`]).
    keeping: u64,
    /// Whether the bitmap asked for their room ([`Collector::give_room`]): they end as
    /// they are returned, and no other is made.
    gave: bool,
    /// The rooms kept by workers that threads waiting in [`Collector::give_room`] hold:
    /// they come back only once their thread stops waiting.
    held_waiting: u64,
    /// The waits of [`Collector::give_room`] that ended: a wait ends for every thread
    /// in it at once.
    waits_ended: u64,
    /// The invalid keys of the workers given up since.
    invalid: InvalidKeys,
}

/// The distinct-key pass: gathers the keys of one input from any number of threads,
/// each through a [`Worker`], spilling to the scratch whenever their tables reach the
/// budget. A worker appends every run it spills to one scratch file of its own.
///
/// At most `available budget / (32 × 352 KiB)` workers exist — one per 11 MiB, 1 to
/// 1,024. The first one's base is reserved when the collector is made, the others' are
/// asked of the budget as threads need them, so a build fits a budget with one worker
/// whatever the number of threads: a thread that finds every worker in use and no room
/// for another waits for one (a native thread pool only; without threads there is one
/// worker and no wait). The workers of a bitmap keep no table: 53 of them share the
/// first one's base, and each one more, up to 1,024, takes 6 KiB of the budget while it
/// has them. When the bitmap then lacks room for a block, these end, the idle ones at
/// once and the others with the chunks they read, each keeping its room until then,
/// and the block waits for them: none keeps room the bitmap needs, and none holds
/// anything outside its room.
///
/// Where the scratch is held in memory, the runs take the budget that the tables share:
/// each worker holds room for its smallest run throughout, and more as its table grows. One
/// that has spilled and finds no room for its next run ends, and its thread goes on with
/// the next worker returned. The last one has all that the others leave, so a pass fails
/// only when the budget does not hold the runs, whichever worker reads which chunk.
pub struct Collector<'a, Sc: Scratch> {
    column: IdColumnType,
    kind: KeyKind,
    order: IdOrder,
    seed: u64,
    accountant: &'a dyn MemoryAccountant,
    stage: Stage<'a>,
    scratch: &'a Sc,
    pool: Mutex<Pool<'a, Sc::Writer>>,
    returned: Condvar,
    /// What each worker after the first reserves for the whole pass: a bitmap's workers
    /// nothing.
    base: u64,
    pub(super) dense: Option<DenseBits<'a>>,
    /// Keys at or above this end the bitmap ([`BuildOptions::max_keys`]).
    dense_limit: u64,
    /// Whether more than one worker was made: threads then share the bitmap.
    shared: AtomicBool,
    /// The pass counts the keys of a bitmap that the budget refused: the workers
    /// follow the largest key ([`Collector::largest`]), end at one the bitmap does not
    /// hold, and keep in their tables the keys of the sample alone: the count needs no
    /// other, and a table of every key would write every key read to the scratch. The
    /// keys are set in a set that counts ([`DenseBits::counting`]) while the budget
    /// holds it.
    counting: Option<Counting<'a>>,
    /// What is [set aside](Scratch::set_aside) for the runs where the scratch is held in
    /// memory: those spilled, and the room of each worker ([`WorkerState::room`]). A table
    /// that took all the budget has would leave no room to spill it.
    rooms: Option<Mutex<u64>>,
    /// [`Built::lowered`](super::Built::lowered), from the keys until now.
    lowered: AtomicBool,
    /// The forms whose keys are put in lowercase, where the kind is [`KeyKind::Bytes`].
    lowercase: Lowercase,
    /// What the columns of text have.
    forms: Forms,
}

/// The count of the keys of a refused bitmap.
struct Counting<'a> {
    /// The set that counts, made once the source holds what it reads in, if the budget
    /// then held its first block.
    set: Option<DenseBits<'a>>,
    /// Whether the budget refused it a block: it then counts no more.
    refused: AtomicBool,
}

impl<Sc: Scratch> std::fmt::Debug for Collector<'_, Sc> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Collector")
            .field("column", &self.column)
            .field("kind", &self.kind)
            .field("order", &self.order)
            .field("workers", &lock(&self.pool).cap)
            .finish_non_exhaustive()
    }
}

impl<'a, Sc: Scratch> Collector<'a, Sc> {
    /// A collector for keys of `kind` from a column of type `column`. With
    /// `options.dense`, integer keys in sorted order are collected in a bitmap; a key
    /// outside `0..2^32` then makes [`Worker::add`] fail with
    /// [`DictionaryError::NotDense`], and the pass must start again without it.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Unsupported`] for a column type or a kind the dictionary
    /// cannot store (a width outside 1 to 64 bytes); [`DictionaryError::Budget`] if the
    /// first worker's base does not fit the budget.
    pub fn new(
        column: IdColumnType,
        kind: KeyKind,
        options: &BuildOptions,
        accountant: &'a dyn MemoryAccountant,
        scratch: &'a Sc,
    ) -> Result<Self, DictionaryError> {
        check_stored(column, Some(kind))?;
        let order = options.order.resolve(kind);
        let dense_limit = bitmap_limit(options.max_keys);
        let dense = if options.dense && kind == KeyKind::Integers && order == IdOrder::SortedKey {
            Some(DenseBits::new(accountant)?)
        } else {
            None
        };
        let (cap, first, base) = match dense {
            Some(_) => (MAX_WORKERS, WORKER_BASE, 0),
            None => (
                worker_cap(accountant.available()),
                SKETCHED_BASE,
                SKETCHED_BASE,
            ),
        };
        let stage = Stage::open(accountant);
        stage.enter(Pass::Read);
        let first = Reservation::new(*stage.at(Held::Workers), DISTINCT_KEYS, first)?;
        Ok(Self {
            column,
            kind,
            order,
            seed: options.hash_seed,
            accountant,
            stage,
            scratch,
            pool: Mutex::new(Pool {
                idle: Vec::new(),
                retired: Vec::new(),
                created: 0,
                cap,
                first: Some(first),
                keeping: 0,
                gave: false,
                held_waiting: 0,
                waits_ended: 0,
                invalid: InvalidKeys::default(),
            }),
            returned: Condvar::new(),
            base,
            dense,
            dense_limit,
            shared: AtomicBool::new(false),
            counting: None,
            rooms: None,
            lowered: AtomicBool::new(false),
            lowercase: Lowercase::default(),
            forms: Forms::of(kind),
        })
    }

    /// From here on the keys of the forms `lowercase` are in lowercase.
    pub(super) fn lower(&mut self, lowercase: Lowercase) {
        self.lowercase = lowercase;
    }

    /// From here on the pass counts the keys of a bitmap that the budget refused.
    pub(super) fn count(&mut self) {
        self.counting = Some(Counting {
            set: None,
            refused: AtomicBool::new(false),
        });
    }

    /// From here on the workers hold room for their runs where the scratch is held in
    /// memory, the first one from now. Nothing else is set aside for the files yet.
    ///
    /// # Errors
    ///
    /// The budget does not hold the first one's.
    pub(crate) fn leave_rooms(&mut self) -> Result<(), InsufficientBudget> {
        if self.dense.is_none() && self.scratch.in_memory().is_some() {
            self.scratch.set_aside(SMALLEST_RUN)?;
            self.rooms = Some(Mutex::new(SMALLEST_RUN));
        }
        Ok(())
    }

    /// Sets aside `more` bytes for the runs, where the scratch is held in memory.
    fn take_room(&self, more: u64) -> Result<(), InsufficientBudget> {
        if let Some(rooms) = &self.rooms {
            let mut rooms = lock(rooms);
            self.scratch.set_aside(*rooms + more)?;
            *rooms += more;
        }
        Ok(())
    }

    /// The bit of the integer key of `code` in the bitmap.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::NotDense`] when the bitmap does not hold it.
    #[inline]
    fn dense_bit(&self, code: u64) -> Result<u32, DictionaryError> {
        dense_index(self.column, code)
            .filter(|&bit| u64::from(bit) < self.dense_limit)
            .ok_or(DictionaryError::NotDense)
    }

    pub(super) fn counts(&self) -> bool {
        self.counting.is_some()
    }

    /// What the set of the keys counted holds, when the budget held the set that counts
    /// them to the end; the set is given back.
    pub(super) fn counted(&mut self) -> Option<SetBytes> {
        let counting = self.counting.take()?;
        let set = counting.set.filter(|_| !counting.refused.into_inner())?;
        Some(set.counted())
    }

    /// A worker for the calling thread: an idle one, the first one, a new one while
    /// fewer than the collector's limit exist and the budget has room for its base, or
    /// else the next one returned (this waits). A thread that already holds one of this
    /// collector's workers never waits — its own worker could only come back through it
    /// — but gets one more, with a base asked of the budget.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Budget`] only in that nested case, when the budget cannot give
    /// the extra base or, where the scratch is held in memory, the room for a run of its
    /// smallest table; those of the first worker were reserved before the pass.
    pub fn worker(&self) -> Result<Worker<'_, 'a, Sc>, DictionaryError> {
        let me = std::ptr::from_ref(self).addr();
        let nested = HOLDING.with(|h| h.borrow().iter().any(|&(c, _)| c == me));
        let mut pool = lock(&self.pool);
        let (base, keep) = loop {
            if let Some(state) = pool.idle.pop() {
                drop(pool);
                return Ok(self.lend(state));
            }
            if let Some(first) = pool.first.take() {
                pool.created += 1;
                break (first, None);
            }
            let beyond = self.dense.is_some() && pool.created >= BITMAP_WORKERS;
            let workers = *self.stage.at(Held::Workers);
            let reserve = |bytes| Reservation::new(workers, DISTINCT_KEYS, bytes);
            if pool.created < pool.cap
                && let Ok(keep) = beyond.then(|| reserve(BITMAP_WORKER)).transpose()
                && let Ok(base) = reserve(self.base)
                && self.take_room(SMALLEST_RUN).is_ok()
            {
                pool.created += 1;
                pool.keeping += u64::from(beyond);
                self.shared.store(true, Ordering::Relaxed);
                break (base, keep);
            }
            if nested {
                drop(pool);
                self.shared.store(true, Ordering::Relaxed);
                let base = reserve(self.base)?;
                self.take_room(SMALLEST_RUN)?;
                break (base, None);
            }
            pool = self
                .returned
                .wait(pool)
                .unwrap_or_else(PoisonError::into_inner);
        };
        let mut base = base;
        let (flush, sketch) = match self.dense {
            None => (
                base.split_off(FLUSH_BYTES),
                (KeySketch::new(), base.split_off(SKETCH_BYTES)),
            ),
            Some(_) => (base.split_off(0), (KeySketch::default(), base.split_off(0))),
        };
        Ok(self.lend(WorkerState {
            table: KeyTable::new(self.accountant.pages()),
            credit: Credit::from_reservation(base),
            room: self.rooms.as_ref().map_or(0, |_| SMALLEST_RUN),
            _flush: flush,
            spilled: None,
            sketch,
            invalid: InvalidKeys::default(),
            largest: None,
            beyond: keep.is_some(),
            keep,
        }))
    }

    /// Asks the workers of a bitmap beyond those the first base holds for their room,
    /// when the bitmap lacked room for a block, and waits until none keeps any but
    /// those the waiting threads hold. No such worker is made from here on. The idle ones end
    /// now; the others as they are returned, with the chunk they read, each with its
    /// room until then; `st`, the caller's, gives its invalid keys to the pool and its
    /// room now, and holds nothing from here. Says whether there was any room, given
    /// back now or before: a block may have been refused just before another thread
    /// asked.
    ///
    /// A worker a waiting thread holds besides its `st` (a parallel call nested in
    /// [`KeySource::read_chunk`]) is returned only once its thread stops waiting: its
    /// room is not waited for, and the block may then be refused again. The wait ends
    /// for all the threads in it at once, so that none waits again for the room of
    /// one that has left.
    fn give_room(&self, st: &mut WorkerState<'a, Sc::Writer>) -> bool {
        let me = std::ptr::from_ref(self).addr();
        let mut pool = lock(&self.pool);
        if pool.keeping == 0 {
            return pool.gave;
        }
        pool.gave = true;
        pool.cap = BITMAP_WORKERS;
        let (ended, idle) = std::mem::take(&mut pool.idle)
            .into_iter()
            .partition(|st| st.beyond);
        pool.idle = idle;
        for st in ended {
            pool.end(&st);
        }
        if st.keep.take().is_some() {
            held_here(me, true, Some(false));
            pool.keeping -= 1;
            pool.invalid.merge(&std::mem::take(&mut st.invalid));
            // The last room may be this one: for the threads that wait for it.
            self.returned.notify_all();
        }
        let mine = widen(HOLDING.with(|h| h.borrow().iter().filter(|&&e| e == (me, true)).count()));
        let wait = pool.waits_ended;
        pool.held_waiting += mine;
        self.returned.notify_all();
        while pool.waits_ended == wait && pool.keeping > pool.held_waiting {
            pool = self
                .returned
                .wait(pool)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if pool.waits_ended == wait {
            pool.waits_ended += 1;
            self.returned.notify_all();
        }
        pool.held_waiting -= mine;
        true
    }

    /// Sets `bit` in `dense` once more, when its block was `refused` while the workers
    /// beyond the base kept room ([`Collector::give_room`]).
    #[cold]
    fn set_again(
        &self,
        dense: &DenseBits<'a>,
        bit: u32,
        refused: DictionaryError,
        st: &mut WorkerState<'a, Sc::Writer>,
    ) -> Result<(), DictionaryError> {
        match refused {
            DictionaryError::Budget(_) if self.give_room(st) => dense.set(bit, &mut None, true),
            refused => Err(refused),
        }
    }

    fn lend(&self, state: WorkerState<'a, Sc::Writer>) -> Worker<'_, 'a, Sc> {
        let me = std::ptr::from_ref(self).addr();
        HOLDING.with(|h| h.borrow_mut().push((me, state.keep.is_some())));
        Worker {
            collector: self,
            state: Some(state),
            near: None,
            coded: Vec::new(),
        }
    }

    /// Every key the workers counted, as often as they did ([`KeySketch::read`]).
    pub(super) fn read(&self) -> KeyLengths {
        let mut read = KeyLengths::default();
        let pool = lock(&self.pool);
        for st in pool.idle.iter().chain(&pool.retired) {
            read.merge(&st.sketch.0.read());
        }
        read
    }

    /// The largest key read, in a count of the keys of a refused bitmap.
    pub(super) fn largest(&self) -> Option<u32> {
        let pool = lock(&self.pool);
        let workers = pool.idle.iter().chain(&pool.retired);
        workers.filter_map(|st| st.largest).max()
    }

    /// Spills `st`'s table as one more run of its scratch file and empties it. Where the
    /// scratch is held in memory and the budget has no room for its next run, gives that
    /// refusal: the worker takes no more keys.
    fn flush(
        &self,
        st: &mut WorkerState<'a, Sc::Writer>,
    ) -> Result<Option<InsufficientBudget>, DictionaryError> {
        if st.table.is_empty() {
            return Ok(None);
        }
        let fixed = self.kind.width().is_some();
        st.table.group_entries_by(FINE, |e| e.hash.fine());
        let spilled = match &mut st.spilled {
            Some(spilled) => spilled,
            None => st.spilled.insert(Spilled {
                runs: Spill::new(self.scratch, "id dictionary run")?,
                last: NO_RUN,
                sample: Spill::new(self.scratch, "id dictionary sample")?,
            }),
        };
        let Spilled { runs, last, sample } = spilled;
        let before = runs.bytes + sample.bytes;
        let mut starts = vec![runs.bytes; FINE + 1];
        // The record of the longest key, made once: grown as keys come, it would double
        // past what `FLUSH_BYTES` holds for it.
        let mut record = Vec::with_capacity(28 + MAX_KEY_BYTES);
        let mut fine = 0;
        for e in st.table.entries() {
            while fine < e.hash.fine() {
                fine += 1;
                starts[fine] = runs.bytes;
            }
            let key = st.table.key(e);
            record.clear();
            record.extend_from_slice(&e.hash.hi.to_le_bytes());
            record.extend_from_slice(&e.hash.lo.to_le_bytes());
            record.extend_from_slice(&e.pos.to_le_bytes());
            if !fixed {
                let len = u32::try_from(key.len()).expect("a key shorter than 4 GiB");
                record.extend_from_slice(&len.to_le_bytes());
            }
            record.extend_from_slice(key);
            runs.write(&record)?;
            if e.hash.lo.trailing_zeros() >= SAMPLE_BITS {
                sample.write(&record)?;
            }
        }
        while fine < FINE {
            fine += 1;
            starts[fine] = runs.bytes;
        }
        let index_at = runs.bytes;
        runs.write_le(&starts, u64::to_le_bytes)?;
        runs.write(&last.to_le_bytes())?;
        *last = index_at;
        let written = runs.bytes + sample.bytes - before;
        st.table = KeyTable::new(self.accountant.pages());
        let Some(rooms) = &self.rooms else {
            st.credit.reset();
            return Ok(None);
        };
        // The room of a table larger than the smallest is that of its run and of the
        // smallest after it: none of it goes to another worker in between.
        let mut rooms = lock(rooms);
        *rooms = (*rooms + written).saturating_sub(st.room);
        st.credit.reset();
        let refused = self.scratch.set_aside(*rooms + SMALLEST_RUN).err();
        st.room = refused.map_or(SMALLEST_RUN, |_| 0);
        *rooms += st.room;
        self.scratch.set_aside(*rooms)?;
        Ok(refused)
    }

    /// Holds room for the run of the table of `st`, as it grows, and for the smallest one
    /// after it, where the scratch is held in memory. False if the budget has none: the
    /// table is to be spilled, in the room it had before it grew.
    fn hold_room(&self, st: &mut WorkerState<'a, Sc::Writer>) -> bool {
        if self.rooms.is_none() || st.table.within(SMALLEST_KEYS, widen(MAX_KEY_BYTES)) {
            return true;
        }
        let room = st.table.run_bytes() + RUN_INDEX + SMALLEST_RUN;
        if room > st.room {
            if self.take_room(room - st.room).is_err() {
                return false;
            }
            st.room = room;
        }
        true
    }

    /// Ends the pass: spills what the workers hold and seals their scratch files.
    /// Every [`Worker`] must have been dropped.
    ///
    /// # Errors
    ///
    /// Scratch errors.
    pub fn finish(self) -> Result<Distinct<'a, Sc>, DictionaryError> {
        let (mut states, mut invalid) = {
            let mut pool = lock(&self.pool);
            let mut states = std::mem::take(&mut pool.idle);
            states.append(&mut pool.retired);
            (states, std::mem::take(&mut pool.invalid))
        };
        let (mut runs, mut samples) = (Vec::new(), Vec::new());
        for st in &mut states {
            self.flush(st)?;
            invalid.merge(&st.invalid);
            if let Some(spilled) = st.spilled.take() {
                runs.push(Runs {
                    source: spilled.runs.seal(self.scratch)?,
                    last: spilled.last,
                });
                samples.push(spilled.sample.seal(self.scratch)?);
            }
        }
        self.stage.enter(Pass::Merge);
        let at = |term| *self.stage.at(term);
        // The workers' sketches merged into the first one's, through a buffer of one
        // sketch. A bitmap counts its keys itself: its workers give back all they hold.
        if self.dense.is_some() {
            states.clear();
        }
        let mut states = states.into_iter();
        let sketch = match states.next() {
            Some(first) => {
                let mut sketch = first.sketch;
                let _spare = Reservation::new(
                    if fault(8) {
                        self.accountant
                    } else {
                        at(Held::Spare)
                    },
                    "id dictionary sample",
                    SKETCH_BYTES,
                )?;
                let mut spare = Vec::with_capacity(sketch.0.capacity());
                for mut st in states {
                    sketch.0.merge(&mut st.sketch.0, &mut spare);
                }
                sketch.0.settle();
                sketch
            }
            None => (
                KeySketch::default(),
                Reservation::new(at(Held::Spare), "id dictionary sample", 0)?,
            ),
        };
        // One entry per sampled key (a key spilled twice was sampled twice), with its
        // smallest position; then copied into arrays of exactly its size, so that the
        // memory held from here on depends on the input only.
        let fixed = self.kind.width();
        let mut credit = Credit::new(at(Held::Merged), "id dictionary sample", 0)?;
        credit.require(widen(READ_WINDOW))?;
        let mut window = filled(self.accountant.pages(), READ_WINDOW, 0_u8)?;
        let mut table = KeyTable::new(self.accountant.pages());
        for run in samples {
            for_each_record(&run, 0, run.len(), fixed, &mut window, |hash, pos, key| {
                if table.insert(hash, pos, key, Some(&mut credit))? == Inserted::Full {
                    return Err(refused(self.accountant));
                }
                Ok(())
            })?;
        }
        drop(window);
        let key_bytes: usize = table.entries().iter().map(|e| table.key(e).len()).sum();
        let pages = self.accountant.pages();
        let sample_memory = Reservation::new(
            at(Held::Sample),
            "id dictionary sample",
            sample_bytes(widen(table.len()), widen(key_bytes), pages.rounding()),
        )?;
        let mut sample = Sample {
            items: buf(pages, table.len())?,
            arena: buf(pages, key_bytes)?,
        };
        for e in table.entries() {
            let key = table.key(e);
            sample
                .items
                .push((e.hash, e.pos, sample.arena.len(), key.len()));
            sample.arena.extend_from_slice(key);
        }
        drop(table);
        if fault(4) {
            std::mem::forget(credit);
        } else {
            drop(credit);
        }
        Ok(Distinct {
            column: self.column,
            kind: self.kind,
            order: self.order,
            seed: self.seed,
            accountant: self.accountant,
            stage: self.stage,
            scratch: self.scratch,
            runs,
            sample,
            _sample_memory: sample_memory,
            sketch,
            dense: self.dense.map(DenseBits::settle).transpose()?,
            invalid,
            lowered: self.lowered.into_inner(),
            lowercase: self.lowercase,
            of_whole_columns: self.forms.of_whole_columns(),
        })
    }
}

/// What one thread uses to add keys to a [`Collector`]. Dropping it hands its table
/// back to the collector for the next thread.
pub struct Worker<'c, 'a, Sc: Scratch> {
    collector: &'c Collector<'a, Sc>,
    state: Option<WorkerState<'a, Sc::Writer>>,
    /// Where this thread set its last key of a bitmap.
    near: Option<Near<'c>>,
    /// The values of the dictionary of each column that were added, a bit each
    /// ([`Keys::Coded`]). A worker reads one chunk, where a column has one dictionary, and what
    /// it is read in counts them ([`KeySource::read_chunk`]).
    coded: Vec<Vec<u64>>,
}

/// Calls `add` with the row of each of `codes` and with the code, below `values`, until it is
/// kept: then its bit is set in `added`, and it is passed over.
fn once<E>(
    codes: &[u32],
    values: usize,
    added: &mut Vec<u64>,
    mut add: impl FnMut(u64, usize) -> Result<Added, E>,
) -> Result<(), E> {
    if added.is_empty() {
        *added = vec![0; values.div_ceil(64)];
    }
    for (&code, row) in codes.iter().zip(0..) {
        let (word, bit) = (usize_of(code / 64), 1 << (code % 64));
        if added[word] & bit == 0 && add(row, usize_of(code))? == Added::Kept {
            added[word] |= bit;
        }
    }
    Ok(())
}

impl<Sc: Scratch> std::fmt::Debug for Worker<'_, '_, Sc> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker").finish_non_exhaustive()
    }
}

thread_local! {
    /// A worker this thread holds: its collector (by address), and whether it keeps
    /// room ([`WorkerState::keep`]). Entries alike stand for any of their workers.
    static HOLDING: std::cell::RefCell<Vec<(usize, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Takes from this thread's [`HOLDING`] a worker of collector `me` that keeps room, or
/// not; and puts it back as `then`, if any.
fn held_here(me: usize, keeps: bool, then: Option<bool>) {
    HOLDING.with(|h| {
        let mut h = h.borrow_mut();
        if let Some(at) = h.iter().position(|&e| e == (me, keeps)) {
            h.swap_remove(at);
        }
        h.extend(then.map(|keeps| (me, keeps)));
    });
}

impl<Sc: Scratch> Drop for Worker<'_, '_, Sc> {
    fn drop(&mut self) {
        let me = std::ptr::from_ref(self.collector).addr();
        if let Some(state) = self.state.take() {
            held_here(me, state.keep.is_some(), None);
            let mut pool = lock(&self.collector.pool);
            if state.beyond && pool.gave {
                pool.end(&state);
                drop(state);
            } else {
                pool.idle.push(state);
            }
            drop(pool);
            // Every thread that waits: for a worker, or for the room of those that end.
            self.collector.returned.notify_all();
        }
    }
}

impl<'a, Sc: Scratch> Worker<'_, 'a, Sc> {
    /// Adds `key`, seen at `position`. A key that does not fit the collector's kind
    /// (or is longer than [`MAX_KEY_BYTES`]) is an invalid row: counted, not added.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::NotDense`] when the collector gathers a bitmap, or counts the
    /// keys of one, and the key is outside `0..2^32`; budget and scratch errors.
    ///
    /// # Panics
    ///
    /// Never: a worker holds its state from [`Collector::worker`] until it is dropped.
    #[inline(always)]
    pub fn add(&mut self, position: u64, key: Key<'_>) -> Result<Added, DictionaryError> {
        let c = self.collector;
        let Some(dense) = &c.dense else {
            return self.add_hashed(position, key);
        };
        let Some(code) = int_code(c.column, key) else {
            return Ok(self.invalid(position, key));
        };
        let bit = c.dense_bit(code)?;
        let shared = c.shared.load(Ordering::Relaxed);
        if let Err(refused) = dense.set(bit, &mut self.near, shared) {
            c.set_again(dense, bit, refused, self.held())?;
        }
        Ok(Added::Kept)
    }

    /// Adds the keys of consecutive rows, each of `columns` in turn: the first row's are at
    /// `position` and the next ones, then the next row's. A key that is the one before it in
    /// its column, as in rows sorted by source, is there already.
    ///
    /// # Errors
    ///
    /// As [`add`](Self::add).
    pub(super) fn add_rows(
        &mut self,
        position: u64,
        columns: &[Keys<'_>],
    ) -> Result<(), DictionaryError> {
        let row = widen(columns.len());
        let place = |column| Forms::place(column, columns.len());
        for ((column, keys), first) in columns.iter().enumerate().zip(position..) {
            match *keys {
                Keys::Coded { values, codes } => {
                    self.add_coded((column, place(column)), (first, row), *values, codes)
                }
                Keys::UInt(keys) => {
                    let keys = keys.iter().map(|&k| Key::UInt(k));
                    self.add_column(first, row, keys, Self::add)
                }
                Keys::Int(keys) => {
                    let keys = keys.iter().map(|&k| Key::Int(k));
                    self.add_column(first, row, keys, Self::add)
                }
                Keys::Bytes { .. } => {
                    let keys = (0..keys.len()).map(|row| keys.key(row));
                    let place = place(column);
                    self.add_column(first, row, keys, |worker, position, key| {
                        worker.add_text(place, position, key)
                    })
                }
            }?;
        }
        Ok(())
    }

    /// [`add`](Self::add) of `key`, of the column at `place` of [`Forms`]: what the keys of a
    /// column of text are says which are put in lowercase.
    fn add_text(
        &mut self,
        place: usize,
        position: u64,
        key: Key<'_>,
    ) -> Result<Added, DictionaryError> {
        let c = self.collector;
        if c.column != IdColumnType::Utf8 {
            return self.add(position, key);
        }
        if c.kind == KeyKind::Bytes {
            c.forms.see(place, key);
        }
        let added = self.add(position, key)?;
        if added == Added::Invalid {
            c.forms.mark_mixed(place);
        }
        Ok(added)
    }

    /// `add`s `keys`, the first at `position`, each `row` positions after the one before it.
    #[inline]
    fn add_column<'k>(
        &mut self,
        position: u64,
        row: u64,
        keys: impl Iterator<Item = Key<'k>>,
        add: impl Fn(&mut Self, u64, Key<'k>) -> Result<Added, DictionaryError>,
    ) -> Result<(), DictionaryError> {
        let mut last = None;
        for (key, n) in keys.zip(0..) {
            if last != Some(key) {
                last = match add(self, position + n * row, key)? {
                    Added::Kept => Some(key),
                    Added::Invalid => None,
                };
            }
        }
        Ok(())
    }

    /// Adds the keys that `codes` names in the dictionary `values` of column `column`, at `place` of
    /// [`Forms`], each of
    /// them once: an invalid one at every row that has it, which are as many invalid rows.
    fn add_coded(
        &mut self,
        (column, place): (usize, usize),
        (position, row): (u64, u64),
        values: Keys<'_>,
        codes: &[u32],
    ) -> Result<(), DictionaryError> {
        if self.coded.len() <= column {
            self.coded.resize(column + 1, Vec::new());
        }
        let mut added = std::mem::take(&mut self.coded[column]);
        let done = once(codes, values.len(), &mut added, |n, code| {
            self.add_text(place, position + n * row, values.key(code))
        });
        self.coded[column] = added;
        done
    }

    /// Counts `key`, which does not fit the collector's kind.
    #[cold]
    fn invalid(&mut self, position: u64, key: Key<'_>) -> Added {
        let c = self.collector;
        let st = self.held();
        if st.beyond && st.keep.is_none() {
            // A worker that gave its room keeps nothing: the pool takes the key.
            lock(&c.pool).invalid.add(position, key);
        } else {
            st.invalid.add(position, key);
        }
        Added::Invalid
    }

    /// Adds a key to the worker's table.
    fn add_hashed(&mut self, position: u64, key: Key<'_>) -> Result<Added, DictionaryError> {
        let c = self.collector;
        if c.lowercase.is_empty() {
            self.lowers(c.kind.is_address(), key);
            return self.add_as_stored(position, key);
        }
        let mut lower = [0; LONGEST_ADDRESS];
        let stored = c.lowercase.key(key, &mut lower);
        self.lowers(stored != key, key);
        self.add_as_stored(position, stored)
    }

    /// Notes that `key`, which is an address, has a letter that is not kept as it is.
    #[inline]
    fn lowers(&self, is_address: bool, key: Key<'_>) {
        let lowered = &self.collector.lowered;
        if is_address
            && !lowered.load(Ordering::Relaxed)
            && matches!(key, Key::Bytes(text) if text.iter().any(u8::is_ascii_uppercase))
        {
            lowered.store(true, Ordering::Relaxed);
        }
    }

    /// Adds a key, in the case in which it is stored, to the worker's table.
    #[inline]
    fn add_as_stored(&mut self, position: u64, key: Key<'_>) -> Result<Added, DictionaryError> {
        let c = self.collector;
        let mut copy = [0_u8; MAX_FIXED_WIDTH];
        let Some(norm) = c.kind.normalize(c.column, key, &mut copy) else {
            return Ok(self.invalid(position, key));
        };
        if let Some(counting) = &c.counting {
            let bit = c.dense_bit(int_code(c.column, key).ok_or(DictionaryError::NotDense)?)?;
            let st = self.held();
            st.largest = st.largest.max(Some(bit));
            if let Some(set) = &counting.set
                && !counting.refused.load(Ordering::Relaxed)
                && set.set(bit, &mut self.near, true).is_err()
            {
                counting.refused.store(true, Ordering::Relaxed);
            }
        }
        self.insert(position, norm)?;
        Ok(Added::Kept)
    }

    /// Adds an already normalized key.
    pub(crate) fn add_normalized(
        &mut self,
        position: u64,
        norm: &[u8],
    ) -> Result<(), DictionaryError> {
        self.insert(position, norm)
    }

    /// The state it holds from [`Collector::worker`] until it is dropped.
    fn held(&mut self) -> &mut WorkerState<'a, Sc::Writer> {
        (self.state.as_mut()).expect("a worker holds its state until dropped")
    }

    fn insert(&mut self, position: u64, norm: &[u8]) -> Result<(), DictionaryError> {
        let c = self.collector;
        let hash = KeyHash::of(norm, c.seed);
        self.held().sketch.0.add(hash.hi, widen(norm.len()));
        if c.counts() && hash.lo.trailing_zeros() < SAMPLE_BITS {
            return Ok(());
        }
        loop {
            let st = self.held();
            let credit = Some(&mut st.credit);
            let placed = st.table.insert(hash, position, norm, credit)? == Inserted::Done;
            if placed && c.hold_room(st) {
                return Ok(());
            }
            // The base holds a table for any key up to MAX_KEY_BYTES.
            if !placed && st.table.is_empty() {
                return Err(DictionaryError::Budget(InsufficientBudget::new(
                    DISTINCT_KEYS,
                    widen(norm.len()) + TABLE_BASE,
                    c.accountant.available(),
                )));
            }
            // The budget is taken (by this table or by others): spill, keep the base, retry.
            if let Some(refused) = c.flush(st)? {
                self.replace(refused)?;
            }
            if placed {
                return Ok(());
            }
        }
    }

    /// Ends the worker's part of the pass, which was `refused` room for one more run, and
    /// goes on with the next worker returned, whose table may hold what this one lacked. No
    /// other worker is made from here on.
    ///
    /// # Errors
    ///
    /// That refusal when there is no worker to wait for: this is the last one, or this
    /// thread holds another, which could only come back through it.
    #[cold]
    fn replace(&mut self, refused: InsufficientBudget) -> Result<(), DictionaryError> {
        let c = self.collector;
        let me = std::ptr::from_ref(c).addr();
        let mut pool = lock(&c.pool);
        let holds_another = HOLDING.with(|h| h.borrow().iter().filter(|e| e.0 == me).count() > 1);
        if pool.created == 1 || holds_another {
            return Err(DictionaryError::Budget(refused));
        }
        pool.created -= 1;
        pool.cap = pool.created;
        pool.retired.extend(self.state.take());
        drop(pool);
        held_here(me, false, None);
        self.state = c.worker()?.state.take();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value of a dictionary is added once for all the batches of a chunk, and an invalid one
    /// at each of its rows. It fails when the bits are not kept from batch to batch.
    #[test]
    fn a_value_of_a_dictionary_is_added_once() {
        let mut seen = Vec::new();
        let mut added = Vec::new();
        for codes in [&[70, 3, 70, 1, 1, 3][..], &[1, 0, 70, 3, 3]] {
            let done = once(codes, 71, &mut added, |row, code| {
                seen.push((row, code));
                let invalid = code == 3;
                Ok::<_, ()>(if invalid { Added::Invalid } else { Added::Kept })
            });
            done.unwrap();
        }
        let of_first = [(0, 70), (1, 3), (3, 1), (5, 3)];
        assert_eq!(seen, [&of_first[..], &[(1, 0), (3, 3), (4, 3)]].concat());
    }
}
