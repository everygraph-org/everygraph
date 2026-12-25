// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where the dictionary build puts bytes: the [`Scratch`] trait, the bounded parallel
//! rounds every phase runs in, and the external scatter that writes arrays in the order
//! of an index the records arrive out of.

use std::alloc::Allocator;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::sync::{Mutex, PoisonError};

use everygraph_core::le::u32_at;
use everygraph_core::{
    ByteSource, InsufficientBudget, MemoryAccountant, MemoryKind, MemorySource, Pages, Rounding,
    par, widen,
};

use super::DictionaryError;
use super::hash::index;

/// Storage for what the dictionary build does not keep in memory: runs spilled by the
/// distinct-key pass, the intermediate files between phases, and the sections of the
/// finished dictionary.
///
/// A writer is filled sequentially and then sealed into a [`ByteSource`] that reads the
/// same bytes back. Dropping a source frees its storage. Native builds back this with
/// files (in `everygraph-io`, or the page cache); [`MemoryScratch`] keeps everything in
/// memory, for tests, small inputs and the browser. What a scratch holds is outside the
/// memory budget: it stands for the disk, unless it says otherwise
/// ([`in_memory`](Self::in_memory)). So a file-backed writer must not add a buffer
/// of its own: the build already puts a reserved 64 KiB buffer in front of every
/// writer, and a buffer inside an open writer is heap that no ledger counts.
pub trait Scratch: Sync {
    /// What a sealed writer reads back as.
    type Source: ByteSource + Send + Sync;
    /// An append-only writer.
    type Writer: Write + Send;

    /// A new, empty writer. `purpose` names what it will hold, for file names and
    /// error messages.
    ///
    /// # Errors
    ///
    /// The storage could not be created.
    fn create(&self, purpose: &'static str) -> io::Result<Self::Writer>;

    /// Ends `writer` and returns its bytes as a source. A build reads it in order or by
    /// spans, but for the sections of the finished dictionary, whose records the build
    /// looks up in any order unless a job keeps a copy of them (`native::Job::keys`).
    ///
    /// # Errors
    ///
    /// The bytes could not be flushed or reopened.
    fn seal(&self, writer: Self::Writer) -> io::Result<Self::Source>;

    /// The bytes it reserves now in the budget of the build, when its files are on a file
    /// system held in memory (`docs/ux-contract.md` P-18); `None` when they are not.
    fn in_memory(&self) -> Option<u64> {
        None
    }

    /// Reserves `bytes` for all that it will hold at once, the files it has included, when
    /// they are held in memory: a step that takes what the budget leaves then leaves room
    /// for what it writes. What was set aside before is given back, but for the files.
    ///
    /// # Errors
    ///
    /// [`InsufficientBudget`] when the budget does not hold them.
    fn set_aside(&self, bytes: u64) -> Result<(), InsufficientBudget> {
        let _ = bytes;
        Ok(())
    }
}

/// A [`Scratch`] that keeps every writer in memory.
#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryScratch;

impl Scratch for MemoryScratch {
    type Source = MemorySource<Vec<u8>>;
    type Writer = Vec<u8>;

    fn create(&self, _purpose: &'static str) -> io::Result<Vec<u8>> {
        Ok(Vec::new())
    }

    fn seal(&self, writer: Vec<u8>) -> io::Result<Self::Source> {
        Ok(MemorySource::new(writer))
    }
}

/// Size of the write buffer in front of every scratch writer.
pub(crate) const WRITE_BUFFER: usize = 64 << 10;

/// A buffered scratch writer that counts what it wrote.
pub(crate) struct Spill<W: Write> {
    inner: io::BufWriter<W>,
    pub(crate) bytes: u64,
}

impl<W: Write> Spill<W> {
    pub(crate) fn new<Sc: Scratch<Writer = W>>(
        scratch: &Sc,
        purpose: &'static str,
    ) -> io::Result<Self> {
        Ok(Self {
            inner: io::BufWriter::with_capacity(WRITE_BUFFER, scratch.create(purpose)?),
            bytes: 0,
        })
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.bytes += widen(bytes.len());
        self.inner.write_all(bytes)
    }

    /// Writes `values`, each as the bytes `le` gives.
    pub(crate) fn write_le<T: Copy, const N: usize>(
        &mut self,
        values: &[T],
        le: fn(T) -> [u8; N],
    ) -> io::Result<()> {
        values.iter().try_for_each(|&v| self.write(&le(v)))
    }

    pub(crate) fn seal<Sc: Scratch<Writer = W>>(self, scratch: &Sc) -> io::Result<Sc::Source> {
        let inner = self
            .inner
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        scratch.seal(inner)
    }
}

/// A buffer of the build, allocated from the accountant's [`Pages`]: a large one is
/// given back to the system when it is dropped (`everygraph_core::Pages`).
pub(crate) type Buf<T> = Vec<T, &'static (dyn Allocator + Sync)>;

/// The system refused a buffer of `bytes` bytes that the budget had room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoMemory {
    pub(crate) bytes: u64,
}

impl From<NoMemory> for DictionaryError {
    fn from(e: NoMemory) -> Self {
        Self::AllocationFailed { bytes: e.bytes }
    }
}

/// An empty buffer with room for `capacity` elements, allocated fallibly: a page
/// backend can refuse a map the budget allowed (`vm.max_map_count`).
pub(crate) fn buf<T>(pages: Pages, capacity: usize) -> Result<Buf<T>, NoMemory> {
    let mut v = Vec::new_in(pages.allocator());
    v.try_reserve_exact(capacity).map_err(|_| NoMemory {
        bytes: widen(capacity).saturating_mul(widen(size_of::<T>())),
    })?;
    Ok(v)
}

/// A buffer of `len` copies of `value`.
pub(crate) fn filled<T: Clone>(pages: Pages, len: usize, value: T) -> Result<Buf<T>, NoMemory> {
    let mut v = buf(pages, len)?;
    v.resize(len, value);
    Ok(v)
}

/// Reads `len` bytes at `offset` of `source`, a section, into a new buffer.
pub(crate) fn read_range(
    source: &dyn ByteSource,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, DictionaryError> {
    let len = usize::try_from(len)
        .map_err(|_| DictionaryError::Corrupt("a section larger than memory"))?;
    let mut buf = vec![0_u8; len];
    source.read_at(offset, &mut buf)?;
    Ok(buf)
}

/// Reads a whole file of the scratch into a buffer from `pages`.
pub(crate) fn read_all(source: &dyn ByteSource, pages: Pages) -> Result<Buf<u8>, DictionaryError> {
    let len = usize::try_from(source.len())
        .map_err(|_| DictionaryError::Corrupt("a scratch file larger than memory"))?;
    // Zeroed first: `read_at` fills initialized bytes, and safe code has no zeroed
    // allocation through an allocator other than the global one.
    let mut bytes = filled(pages, len, 0)?;
    source
        .read_at(0, &mut bytes)
        .map_err(DictionaryError::ScratchRead)?;
    Ok(bytes)
}

/// Memory reserved against the accountant, released on drop.
pub(crate) struct Reservation<'a> {
    accountant: &'a dyn MemoryAccountant,
    purpose: &'static str,
    bytes: u64,
}

impl<'a> Reservation<'a> {
    pub(crate) fn new(
        accountant: &'a dyn MemoryAccountant,
        purpose: &'static str,
        bytes: u64,
    ) -> Result<Self, DictionaryError> {
        accountant.try_reserve(purpose, MemoryKind::Anonymous, bytes)?;
        Ok(Self {
            accountant,
            purpose,
            bytes,
        })
    }

    /// Moves up to `bytes` of this reservation into a new one with the same purpose,
    /// without asking the accountant (so nobody can take them in between).
    pub(crate) fn split_off(&mut self, bytes: u64) -> Self {
        let moved = bytes.min(self.bytes);
        self.bytes -= moved;
        Self {
            accountant: self.accountant,
            purpose: self.purpose,
            bytes: moved,
        }
    }

    /// Takes over the bytes of `other`, a reservation of the same purpose, without
    /// asking the accountant.
    pub(crate) fn absorb(&mut self, mut other: Self) {
        debug_assert_eq!(self.purpose, other.purpose);
        self.bytes += std::mem::take(&mut other.bytes);
    }

    /// Gives back everything above `keep` bytes.
    pub(crate) fn shrink_to(&mut self, keep: u64) {
        if self.bytes > keep {
            self.accountant
                .release(self.purpose, MemoryKind::Anonymous, self.bytes - keep);
            self.bytes = keep;
        }
    }

    /// Reserves `more` bytes in addition.
    pub(crate) fn grow(&mut self, more: u64) -> Result<(), DictionaryError> {
        self.accountant
            .try_reserve(self.purpose, MemoryKind::Anonymous, more)?;
        self.bytes += more;
        Ok(())
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn purpose(&self) -> &'static str {
        self.purpose
    }

    /// What the accountant has left.
    pub(crate) fn available(&self) -> u64 {
        self.accountant.available()
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.accountant
            .release(self.purpose, MemoryKind::Anonymous, self.bytes);
    }
}

impl std::fmt::Debug for Reservation<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reservation")
            .field("purpose", &self.purpose)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

/// Runs `run` on every task of `0..tasks`, in parallel rounds, and hands the results to
/// `consume` in task order.
///
/// Each task is given a reservation of its `cost` (an estimate) before its round
/// starts; it may grow it while it runs and returns it with its result, so that the
/// memory a result holds stays reserved until it is consumed. A round first reserves
/// its lists of grants and results for the most tasks it may take ([`round_entry`] a
/// task; half as many while they do not fit), then takes the next tasks for as long as
/// their reservations are granted, and keeps the lists of the tasks it took. Where the
/// lists leave no room for the first grant, the round takes one task. A task refused
/// memory while it runs, in a round with others, is run again in a smaller round (with
/// the tasks after it); a task refused alone is an error. The results do not depend on
/// how the tasks were grouped into rounds.
pub(crate) fn in_rounds<'a, R, F, C>(
    accountant: &'a dyn MemoryAccountant,
    purpose: &'static str,
    tasks: usize,
    cost: impl Fn(usize) -> u64,
    run: F,
    mut consume: C,
) -> Result<(), DictionaryError>
where
    R: Send,
    F: Fn(usize, Reservation<'a>) -> Result<(R, Reservation<'a>), DictionaryError> + Send + Sync,
    C: FnMut(usize, R) -> Result<(), DictionaryError>,
{
    let per_grant = size_of::<Mutex<Option<Reservation<'a>>>>();
    let per_result = round_entry::<R>() - per_grant;
    let mut next = 0;
    // Most tasks a round may take; halved when a task is refused memory mid-way.
    let mut cap = tasks;
    while next < tasks {
        let mut most = cap.min(tasks - next);
        let (mut lists, grants) = loop {
            let size = widen(most * (per_grant + per_result));
            let lists = match Reservation::new(accountant, purpose, size) {
                Ok(lists) => lists,
                Err(e) if most == 1 => return Err(e),
                Err(_) => {
                    most /= 2;
                    continue;
                }
            };
            let mut grants = Vec::with_capacity(most);
            for task in next..next + most {
                match Reservation::new(accountant, purpose, cost(task)) {
                    Ok(r) => grants.push(Mutex::new(Some(r))),
                    Err(e) if most == 1 => return Err(e),
                    Err(_) => break,
                }
            }
            if grants.is_empty() {
                most = 1;
                continue;
            }
            break (lists, grants);
        };
        let taken = grants.len();
        lists.shrink_to(widen(most * per_grant + taken * per_result));
        let one = NonZeroUsize::MIN;
        let results = par::map_ranges(taken, one, |r| {
            let grant = grants[r.start]
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .expect("each grant is taken once");
            run(next + r.start, grant)
        });
        let alone = taken == 1;
        let mut done = 0;
        for result in results {
            match result {
                Ok((r, reservation)) => {
                    consume(next + done, r)?;
                    drop(reservation);
                }
                // Refused memory while others ran: retry from here in smaller rounds.
                // What came after it in this round is computed again.
                Err(DictionaryError::Budget(_)) if !alone => break,
                Err(e) => return Err(e),
            }
            done += 1;
        }
        if done < taken {
            cap = (taken / 2).max(1);
        } else {
            cap = cap.saturating_mul(2).min(tasks);
        }
        next += done;
    }
    Ok(())
}

/// What [`in_rounds`] reserves for each task of a round with results of type `R`: its
/// grant and its result in the round's lists.
pub(crate) const fn round_entry<R>() -> usize {
    size_of::<Mutex<Option<Reservation<'static>>>>()
        + size_of::<Result<(R, Reservation<'static>), DictionaryError>>()
}

/// Writes records that arrive in any order into an array ordered by their target
/// index, through range files: records are appended to the file of their target's
/// range, and each range is then loaded, ordered and written out in turn.
///
/// Every target in `0..n` must receive exactly one record. Payloads are `width` bytes,
/// or of any length when `width` is `None` (then the record carries its length and the
/// output gets an offsets array).
pub(crate) struct Scatter<'a, Sc: Scratch> {
    n: u64,
    range_len: u64,
    width: Option<usize>,
    ranges: Vec<Spill<Sc::Writer>>,
    _buffers: Reservation<'a>,
}

impl<'a, Sc: Scratch> Scatter<'a, Sc> {
    /// A scatter over `0..n` whose ranges each hold about `range_bytes` of records.
    pub(crate) fn new(
        scratch: &Sc,
        accountant: &'a dyn MemoryAccountant,
        n: u64,
        width: Option<usize>,
        record_bytes: u64,
        range_bytes: u64,
    ) -> Result<Self, DictionaryError> {
        let per_range = (range_bytes / record_bytes.max(1)).max(1 << 12);
        let count = n.div_ceil(per_range).max(1);
        let range_len = n.div_ceil(count).max(1);
        let count = n.div_ceil(range_len).max(1);
        // Each range's write buffer, and its entries in the lists of ranges and of the
        // sources they are sealed into.
        let each = WRITE_BUFFER + size_of::<Spill<Sc::Writer>>() + size_of::<Sc::Source>();
        let buffers = Reservation::new(
            accountant,
            "id dictionary write buffers",
            count * widen(each),
        )?;
        let mut ranges = Vec::with_capacity(index(count));
        for _ in 0..count {
            ranges.push(Spill::new(scratch, "id dictionary scatter")?);
        }
        Ok(Self {
            n,
            range_len,
            width,
            ranges,
            _buffers: buffers,
        })
    }

    pub(crate) fn range_len(&self) -> u64 {
        self.range_len
    }

    pub(crate) fn range_count(&self) -> usize {
        self.ranges.len()
    }

    /// What a record starts with, and how many of its bytes: the target and, for a
    /// payload of any length, that length.
    fn head(width: Option<usize>, target: u32, payload: &[u8]) -> ([u8; 8], usize) {
        let mut head = [0; 8];
        head[..4].copy_from_slice(&target.to_le_bytes());
        if width.is_some() {
            return (head, 4);
        }
        let len = u32::try_from(payload.len()).expect("a key shorter than 4 GiB");
        head[4..].copy_from_slice(&len.to_le_bytes());
        (head, 8)
    }

    /// Encodes one record into `out` (the caller groups records by range).
    pub(crate) fn encode<A: Allocator>(
        width: Option<usize>,
        target: u32,
        payload: &[u8],
        out: &mut Vec<u8, A>,
    ) {
        let (head, len) = Self::head(width, target, payload);
        out.extend_from_slice(&head[..len]);
        out.extend_from_slice(payload);
    }

    /// Appends the record of `target` to the file of its range, through that file's
    /// write buffer.
    pub(crate) fn put(&mut self, target: u32, payload: &[u8]) -> io::Result<()> {
        let (head, len) = Self::head(self.width, target, payload);
        let range = &mut self.ranges[index(u64::from(target) / self.range_len)];
        range.write(&head[..len])?;
        range.write(payload)
    }

    /// Appends encoded records, all for range `range`.
    pub(crate) fn append(&mut self, range: usize, records: &[u8]) -> io::Result<()> {
        self.ranges[range].write(records)
    }

    /// Writes the array: payloads in target order into `out` and, for variable-width
    /// payloads, `n + 1` little-endian `u64` offsets (from `offset_base`) into
    /// `offsets`.
    pub(crate) fn finish(
        self,
        scratch: &Sc,
        accountant: &dyn MemoryAccountant,
        out: &mut Spill<Sc::Writer>,
        mut offsets: Option<&mut Spill<Sc::Writer>>,
    ) -> Result<(), DictionaryError> {
        let Self {
            n,
            range_len,
            width,
            ranges,
            _buffers,
        } = self;
        let mut sources = Vec::with_capacity(ranges.len());
        for range in ranges {
            sources.push(range.seal(scratch)?);
        }
        let mut position = 0_u64;
        if let Some(o) = offsets.as_deref_mut() {
            o.write(&0_u64.to_le_bytes())?;
        }
        let rounding = accountant.pages().rounding();
        in_rounds(
            accountant,
            "id dictionary scatter",
            sources.len(),
            |r| {
                let targets = range_len.min(n - widen(r) * range_len);
                placing(width, sources[r].len(), targets, rounding)
            },
            |r, grant| {
                let base = widen(r) * range_len;
                let len = range_len.min(n - base);
                let records = read_all(&sources[r], accountant.pages())?;
                Ok((
                    place(&records, width, base, len, accountant.pages())?,
                    grant,
                ))
            },
            |_, (bytes, lens)| {
                out.write(&bytes)?;
                if let Some(o) = offsets.as_deref_mut() {
                    for l in lens {
                        position += u64::from(l);
                        o.write(&position.to_le_bytes())?;
                    }
                }
                Ok(())
            },
        )
    }
}

/// The blocks [`placing`] counts.
pub(crate) const PLACING_BLOCKS: usize = 4;

/// What [`Scatter::finish`] holds to place one range of `targets` targets from its
/// `records` bytes of records, whose payloads are `width` bytes or of any length: the
/// records read, and what [`place`] makes of them, each block as `rounding` counts it.
pub(crate) fn placing(width: Option<usize>, records: u64, targets: u64, rounding: Rounding) -> u64 {
    let placed: [u64; PLACING_BLOCKS - 1] = match width {
        Some(w) => [targets * widen(w), targets, 0],
        // A record has a head of 8 bytes before its payload.
        None => [
            targets * widen(size_of::<(usize, &[u8])>()),
            records.saturating_sub(8 * targets),
            4 * targets,
        ],
    };
    rounding.block(records) + placed.iter().map(|&b| rounding.block(b)).sum::<u64>()
}

/// Orders the records of one range `base..base + len`: payloads concatenated in target
/// order, and their lengths for variable-width payloads.
fn place(
    records: &[u8],
    width: Option<usize>,
    base: u64,
    len: u64,
    pages: Pages,
) -> Result<(Buf<u8>, Buf<u32>), DictionaryError> {
    let len = index(len);
    let missing = || DictionaryError::Corrupt("scatter: a target got no record or two");
    let mut at = 0;
    let next = |at: &mut usize| -> Result<(usize, &[u8]), DictionaryError> {
        let field = |at: &mut usize| -> Result<u32, DictionaryError> {
            let bytes = records
                .get(*at..*at + 4)
                .ok_or(DictionaryError::Corrupt("scatter: truncated"))?;
            *at += 4;
            Ok(u32_at(bytes, 0))
        };
        let target = u64::from(field(at)?);
        let size = match width {
            Some(w) => w,
            None => index(u64::from(field(at)?)),
        };
        let payload = records
            .get(*at..*at + size)
            .ok_or(DictionaryError::Corrupt("scatter: truncated"))?;
        *at += size;
        let slot = target
            .checked_sub(base)
            .filter(|t| *t < widen(len))
            .ok_or(DictionaryError::Corrupt("scatter: target out of range"))?;
        Ok((index(slot), payload))
    };
    match width {
        Some(w) => {
            let mut out = filled(pages, len * w, 0_u8)?;
            let mut seen = filled(pages, len, false)?;
            while at < records.len() {
                let (t, payload) = next(&mut at)?;
                if std::mem::replace(&mut seen[t], true) {
                    return Err(missing());
                }
                out[t * w..(t + 1) * w].copy_from_slice(payload);
            }
            if seen.iter().any(|f| !f) {
                return Err(missing());
            }
            Ok((out, buf(pages, 0)?))
        }
        None => {
            let mut items: Buf<(usize, &[u8])> = buf(pages, len)?;
            while at < records.len() {
                items.push(next(&mut at)?);
            }
            items.sort_unstable_by_key(|(t, _)| *t);
            if items.len() != len || items.iter().enumerate().any(|(i, (t, _))| i != *t) {
                return Err(missing());
            }
            let mut out = buf(pages, items.iter().map(|(_, p)| p.len()).sum())?;
            let mut lens = buf(pages, len)?;
            for &(_, p) in &items {
                out.extend_from_slice(p);
                lens.push(u32::try_from(p.len()).expect("a key shorter than 4 GiB"));
            }
            Ok((out, lens))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

    use super::*;
    use everygraph_core::{Budget, InsufficientBudget};

    fn scatter_and_read(
        n: u32,
        width: Option<usize>,
        range_bytes: u64,
        budget: u64,
    ) -> (Vec<u8>, Vec<u8>) {
        let scratch = MemoryScratch;
        let budget = Budget::new(budget);
        let mut s = Scatter::new(&scratch, &budget, u64::from(n), width, 8, range_bytes).unwrap();
        // Targets in a scrambled order; payload = the target's bytes, repeated for
        // variable width by (target % 3).
        let payload = |t: u32| -> Vec<u8> {
            match width {
                Some(w) => t.to_le_bytes().iter().copied().cycle().take(w).collect(),
                None => t.to_le_bytes().repeat(usize::try_from(t % 3).unwrap()),
            }
        };
        let mut by_range: Vec<Vec<u8>> = vec![Vec::new(); s.range_count()];
        for i in 0..n {
            let t = u32::try_from((u64::from(i) * 7919) % u64::from(n)).unwrap();
            let range = index(u64::from(t) / s.range_len());
            Scatter::<'_, MemoryScratch>::encode(width, t, &payload(t), &mut by_range[range]);
        }
        for (r, bytes) in by_range.iter().enumerate() {
            s.append(r, bytes).unwrap();
        }
        let mut out = Spill::new(&scratch, "out").unwrap();
        let mut offsets = Spill::new(&scratch, "offsets").unwrap();
        s.finish(
            &scratch,
            &budget,
            &mut out,
            width.is_none().then_some(&mut offsets),
        )
        .unwrap();
        assert_eq!(budget.available(), budget.limit(), "everything released");
        let expected: Vec<u8> = (0..n).flat_map(payload).collect();
        let out = read_all(&out.seal(&scratch).unwrap(), Pages::HEAP).unwrap();
        assert_eq!(*out, expected);
        let offsets = read_all(&offsets.seal(&scratch).unwrap(), Pages::HEAP).unwrap();
        (out.to_vec(), offsets.to_vec())
    }

    /// A budget that holds one task at a time, with its entry in the lists of its round:
    /// a hundred rounds, each complete, so the round size grows after each of them and
    /// must stay a valid bound.
    #[test]
    fn rounds_limited_by_the_budget_run_every_task_in_order() {
        let budget = Budget::new(10 + widen(round_entry::<usize>()));
        let mut seen = Vec::new();
        in_rounds(
            &budget,
            "task",
            100,
            |_| 10,
            |t, grant| Ok((t, grant)),
            |i, t| {
                seen.push((i, t));
                Ok(())
            },
        )
        .unwrap();
        assert!(seen.iter().copied().eq((0..100).map(|i| (i, i))));
        assert_eq!(budget.used(), 0);
        assert_eq!(budget.peak(), budget.limit());
    }

    /// A scatter reserves, for each of its ranges, a write buffer and its entries in the
    /// lists of ranges and of their sources, each list made at its length.
    #[test]
    fn a_scatter_reserves_its_buffers_and_the_entries_of_its_ranges() {
        let budget = Budget::new(1 << 30);
        let s = Scatter::new(&MemoryScratch, &budget, 3 << 18, Some(4), 8, 1).unwrap();
        let count = s.range_count();
        assert_eq!(count, 192);
        let entry = size_of::<Spill<Vec<u8>>>() + size_of::<MemorySource<Vec<u8>>>();
        assert_eq!(budget.used(), widen(count * (WRITE_BUFFER + entry)));
        assert_eq!(s.ranges.capacity(), count);
        assert!(entry <= crate::ids::build::BUCKET_SMALL, "the plan's bound");
    }

    #[test]
    fn scatter_orders_fixed_and_variable_payloads_whatever_the_range_size() {
        for range_bytes in [1, 1 << 15, 1 << 30] {
            let (a, _) = scatter_and_read(10_007, Some(6), range_bytes, 1 << 30);
            let (b, _) = scatter_and_read(10_007, Some(6), 1 << 30, 1 << 30);
            assert_eq!(a, b);
            let (_, offsets) = scatter_and_read(5000, None, range_bytes, 1 << 30);
            assert_eq!(offsets.len(), 8 * 5001);
        }
        scatter_and_read(0, Some(4), 1, 1 << 20);
    }

    /// Two tasks that fit one at a time, with the lists of one, and not two at once: both
    /// run, one a round.
    #[test]
    fn rounds_take_one_task_where_the_lists_of_more_leave_no_room_for_it() {
        let budget = Budget::new(100 + widen(round_entry::<()>()));
        let mut ran = 0;
        in_rounds(
            &budget,
            "t",
            2,
            |_| 100,
            |_, g| Ok(((), g)),
            |_, ()| {
                ran += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(ran, 2);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn rounds_refuse_a_task_larger_than_the_budget_and_release_on_success() {
        // The lists of a round of the five tasks, and the first four of them.
        let lists = 5 * widen(round_entry::<u64>());
        let budget = Budget::new(100 + lists);
        let tasks = [10_u64, 20, 30, 40, 50];
        let mut seen = Vec::new();
        in_rounds(
            &budget,
            "t",
            tasks.len(),
            |t| tasks[t],
            |t, g| Ok((tasks[t] * 2, g)),
            |i, r| {
                seen.push((i, r));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen, vec![(0, 20), (1, 40), (2, 60), (3, 80), (4, 100)]);
        assert_eq!(budget.used(), 0);
        assert_eq!(budget.peak(), 100 + lists);
        let err = in_rounds(
            &budget,
            "t",
            1,
            |_| 100 + lists,
            |_, g| Ok(((), g)),
            |_, ()| Ok(()),
        )
        .unwrap_err();
        assert!(matches!(err, DictionaryError::Budget(_)));
        assert_eq!(budget.peak(), 100 + lists);
        let lists_of_one = Budget::new(widen(round_entry::<()>()) - 1);
        let err = in_rounds(
            &lists_of_one,
            "t",
            1,
            |_| 0,
            |_, g| Ok(((), g)),
            |_, ()| Ok(()),
        )
        .unwrap_err();
        assert!(matches!(err, DictionaryError::Budget(_)), "{err}");
    }

    /// The tasks of each round of `in_rounds` over `tasks` tasks, each of `cost` bytes, in
    /// `budget`, where task 1 is refused memory the first time it runs, and the bytes
    /// held in `budget` while the first round runs.
    fn rounds(budget: &Budget, tasks: usize, cost: u64, refuse_once: bool) -> (Vec<usize>, u64) {
        let refused = AtomicBool::new(!refuse_once);
        let first_round = AtomicU64::new(0);
        let (mut sizes, ran) = (Vec::new(), AtomicUsize::new(0));
        in_rounds(
            budget,
            "t",
            tasks,
            |_| cost,
            |t, g| {
                let _ = first_round.compare_exchange(0, budget.used(), Relaxed, Relaxed);
                ran.fetch_add(1, Relaxed);
                if t == 1 && !refused.swap(true, Relaxed) {
                    return Err(InsufficientBudget::new("t", 1, 0).into());
                }
                Ok(((), g))
            },
            |_, ()| {
                let ran = ran.swap(0, Relaxed);
                if ran > 0 {
                    sizes.push(ran);
                }
                Ok(())
            },
        )
        .unwrap();
        (sizes, first_round.into_inner())
    }

    /// A round whose lists do not fit for every task left halves them until they do,
    /// takes the tasks whose grants fit, and keeps the lists of those it took; a round
    /// in which a task is refused memory is followed by one of half as many tasks, and a
    /// round that completes by one of twice as many.
    #[test]
    fn rounds_halve_on_refusals_and_double_on_success() {
        let entry = widen(round_entry::<()>());
        let per_grant = widen(size_of::<Mutex<Option<Reservation<'static>>>>());
        let cost = entry / 2;
        // Lists of four tasks and the grants of two; not the lists of eight.
        let budget = Budget::new(4 * entry + 2 * cost);
        let (sizes, held) = rounds(&budget, 8, cost, false);
        assert_eq!(sizes, [2, 3, 3]);
        assert_eq!(held, 4 * per_grant + 2 * (entry - per_grant) + 2 * cost);
        // Task 1 refused in the first round, of six: then three, then the last two.
        let (sizes, _) = rounds(&Budget::new(1 << 30), 6, 1, true);
        assert_eq!(sizes, [6, 3, 2]);
    }
}
