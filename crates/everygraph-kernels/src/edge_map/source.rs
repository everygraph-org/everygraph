// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where the lists come from: the [`Source`] trait, and [`Raw`].
//!
//! | Source | Lists | Per-worker reader |
//! |---|---|---|
//! | [`Raw`] | raw offsets and targets in memory: borrowed slices, or an owned copy in parts | nothing |
//! | [`Compressed`](super::Compressed) | the adjacency codec (ADR 0004): bytes in memory (a heap buffer or a memory map), or read through a [`ByteSource`](everygraph_core::ByteSource) in windows | a decode batch, and a read window for a stream |
//! | [`View`](super::View) | a filtered view of another source: a mask over its lists, or a [`Raw`] copy of the view | the parent's reader and a list buffer |
//!
//! Every source checks what it hands out: a list names only nodes below
//! [`nodes`](Source::nodes). The codec checks the framing of its records, not the graph,
//! so a corrupt file can decode to any `u32`. [`Raw`] checks its arrays when it is made.
//! [`Compressed`](super::Compressed) checks each batch after it decodes it. A prefix or a
//! part of a list that it decodes alone ([`Source::scan_prefixes`], [`Source::list_part`])
//! is checked the same way, but the rest of its record is not read, so damage there goes
//! unseen. Lists are not checked to be sorted, so a kernel must not rely on order for
//! anything but its answer.

use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{MAX_SEGMENT_BYTES, Memory, NodeArray, NodeId, par};
use everygraph_format::adjacency::Adjacency;

use super::{Error, ix};

/// The supertrait that seals [`Source`]: public, in a module no other crate can name.
pub(super) mod sealed {
    /// Implemented by the sources of this crate only.
    #[expect(
        unnameable_types,
        reason = "the seal: a trait no other crate can name, so none can implement Source"
    )]
    pub trait Sealed {}
}

/// Lists of a graph, read in node order (scans) or by node (frontiers).
///
/// The drivers of [`EdgeMap`](super::EdgeMap) call these methods, and so do the point queries
/// of `everygraph-query`, which read a few lists by random access. Each worker holds a
/// [`Reader`](Self::Reader): the buffers that lists are decoded or read into, reserved
/// against the memory budget. A list comes with its first entry: the entries before it in
/// node order, which index the graph's per-entry columns (weights, for example).
///
/// A source provides [`nodes`](Self::nodes), [`entry_offset`](Self::entry_offset),
/// [`in_memory`](Self::in_memory),
/// [`reader`](Self::reader), [`list_bytes`](Self::list_bytes), [`scan`](Self::scan) and
/// [`list`](Self::list); every other method has a default built on them, which a source
/// overrides when it can do better.
///
/// The trait is sealed: only the sources of this crate implement it ([`Raw`],
/// [`Compressed`](super::Compressed), [`View`](super::View)), so its safety contract binds
/// this crate alone, and a method added later breaks no other crate.
///
/// ```compile_fail,E0277
/// use std::ops::Range;
///
/// use everygraph_core::Memory;
/// use everygraph_kernels::edge_map::{Error, Source};
///
/// struct Mine;
///
/// // SAFETY: it hands out no list.
/// unsafe impl Source for Mine {
///     type Reader = ();
///     fn nodes(&self) -> u32 {
///         0
///     }
///     fn entry_offset(&self, _: u32) -> u64 {
///         0
///     }
///     fn in_memory(&self) -> bool {
///         true
///     }
///     fn reader(&self, _: &Memory, _: usize, _: usize) -> Result<(), Error> {
///         Ok(())
///     }
///     fn list_bytes(&self, _: u64, _: u64, _: usize) -> u64 {
///         0
///     }
///     fn scan(
///         &self,
///         (): &mut (),
///         _: Range<u32>,
///         _: impl Fn(u32) -> bool,
///         _: impl FnMut(u32, u64, &[u32]),
///     ) -> Result<(), Error> {
///         Ok(())
///     }
///     fn list<'r>(&'r self, (): &'r mut (), _: u32) -> Result<(u64, &'r [u32]), Error> {
///         Err(Error::Invalid("no list"))
///     }
/// }
/// ```
///
/// # Safety
///
/// The drivers index per-node state with the nodes these methods hand out, without
/// bounds checks. So, for the life of the value, an implementation guarantees:
///
/// - [`nodes`](Self::nodes) returns the same value.
/// - Every list that [`scan`](Self::scan), [`scan_prefixes`](Self::scan_prefixes) and
///   [`lists`](Self::lists) pass to `f`, and every list that [`list`](Self::list) and
///   [`list_part`](Self::list_part) return, names only nodes below `nodes()`.
/// - That check is made on the memory the list is handed out from, after the last write
///   to that memory. A check of other bytes (the file, the map, an earlier read) does
///   not count.
/// - [`scan`](Self::scan), [`scan_prefixes`](Self::scan_prefixes) and
///   [`degrees`](Self::degrees) call `filter` and `f` only with a `v` in the range
///   `nodes`. [`lists`](Self::lists) calls `f` only with a `v` that
///   is an element of `nodes`. [`list`](Self::list) and [`list_part`](Self::list_part)
///   return only for `v < nodes()`.
///
/// The default methods meet these guarantees when the required ones do; a source that
/// overrides one meets them in it too.
pub unsafe trait Source: sealed::Sealed + Sync {
    /// Per-worker state: the buffers lists are decoded or read into.
    type Reader: Send;

    /// Number of nodes.
    fn nodes(&self) -> u32;

    /// Number of entries (the sum of the degrees).
    fn entries(&self) -> u64 {
        self.entry_offset(self.nodes())
    }

    /// Entries before the list of `v`, for `v` in `0..=nodes()`.
    fn entry_offset(&self, v: u32) -> u64;

    /// The degree of `v`, by random access.
    ///
    /// # Panics
    ///
    /// If `v` is not a node.
    fn degree(&self, v: u32) -> u32 {
        let d = self.entry_offset(v + 1) - self.entry_offset(v);
        u32::try_from(d).expect("a degree below 2^32")
    }

    /// Whether a list is read by random access at the cost of its own entries: the data is
    /// in memory, and no other entries are read with it.
    fn in_memory(&self) -> bool;

    /// Calls `f(v, degree)` for each node of `nodes`, in order.
    fn degrees(&self, nodes: Range<u32>, mut f: impl FnMut(u32, u32)) {
        for v in nodes {
            f(v, self.degree(v));
        }
    }

    /// A reader in batches of about `batch` entries and at most `lists` lists. A call with more
    /// nodes is read in more batches: it holds no more.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if its buffers do not fit in the budget.
    fn reader(&self, memory: &Memory, batch: usize, lists: usize) -> Result<Self::Reader, Error>;

    /// The most a reader made with `batch` reserves beyond what it holds when made, to
    /// hand out one list of `entries` entries by [`list`](Self::list), or parts of at
    /// most `part` entries of it by [`list_part`](Self::list_part) (`part` is `entries`
    /// for `list`): a bound a caller adds up before it reads.
    fn list_bytes(&self, entries: u64, part: u64, batch: usize) -> u64;

    /// Called with the nodes of a scan's task before [`scan`](Self::scan) is called for
    /// its blocks, in order. A reader that reads ahead stops at the task's end. The
    /// default ignores it.
    fn begin_task(&self, reader: &mut Self::Reader, nodes: Range<u32>) {
        let _ = (reader, nodes);
    }

    /// Calls `f(v, first_entry, list)` for each node `v` of `nodes` with `filter(v)`, in
    /// order. A batch of consecutive lists is decoded or read before the calls on it,
    /// never list by list. Nothing is decoded or read when `filter` passes no node.
    /// `filter` may be called more than once for a node. It is decided when the node's
    /// batch is decoded or read, so a filter must not depend on what the bodies of the
    /// same batch do.
    ///
    /// # Errors
    ///
    /// The lists could not be read, or are corrupt, or the reader's buffers do not fit
    /// in the budget.
    fn scan(
        &self,
        reader: &mut Self::Reader,
        nodes: Range<u32>,
        filter: impl Fn(u32) -> bool,
        f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error>;

    /// As [`scan`](Self::scan), but `f(v, first_entry, prefix, degree)` receives at least
    /// the first `min(degree, len)` entries of the list of `v`, and the degree. A source
    /// that decodes may then decode no more of each list; the default hands out whole
    /// lists.
    ///
    /// # Errors
    ///
    /// As [`scan`](Self::scan).
    fn scan_prefixes(
        &self,
        reader: &mut Self::Reader,
        nodes: Range<u32>,
        filter: impl Fn(u32) -> bool,
        len: usize,
        mut f: impl FnMut(u32, u64, &[u32], u32),
    ) -> Result<(), Error> {
        let _ = len;
        self.scan(reader, nodes, filter, |v, first, list| {
            f(
                v,
                first,
                list,
                u32::try_from(list.len()).expect("a degree below 2^32"),
            );
        })
    }

    /// Calls `f(v, first_entry, list)` for each node `v` of `nodes`, in the order given and
    /// once for each time it is given, also when its list is empty. A source that decodes or
    /// reads the lists of consecutive nodes together overrides the default, which takes them
    /// one by one, so increasing nodes are the fastest.
    ///
    /// # Errors
    ///
    /// As [`scan`](Self::scan).
    fn lists(
        &self,
        reader: &mut Self::Reader,
        nodes: &[u32],
        mut f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error> {
        for &v in nodes {
            let (first, list) = self.list(reader, v)?;
            f(v, first, list);
        }
        Ok(())
    }

    /// The first entry and the list of `v`.
    ///
    /// # Errors
    ///
    /// As [`scan`](Self::scan).
    fn list<'r>(&'r self, reader: &'r mut Self::Reader, v: u32) -> Result<(u64, &'r [u32]), Error>;

    /// Entries `from..to` of the list of `v`, where `from` is a multiple of four,
    /// `from < to ≤ degree`, and, if `from > 0`, `prev` is entry `from − 1` as this
    /// source handed it out. A source that decodes then decodes no more of the list;
    /// the default reads all of it.
    ///
    /// # Errors
    ///
    /// As [`scan`](Self::scan).
    fn list_part<'r>(
        &'r self,
        reader: &'r mut Self::Reader,
        v: u32,
        (from, prev): (usize, u32),
        to: usize,
    ) -> Result<&'r [u32], Error> {
        let _ = prev;
        let (_, list) = self.list(reader, v)?;
        Ok(list.get(from..to.min(list.len())).unwrap_or_default())
    }

    /// Tells the backend that the lists of `nodes`, in any order, will be read soon.
    /// Advice only; the default ignores it.
    fn prefetch(&self, nodes: &[u32]) {
        let _ = nodes;
    }

    /// Called when a reader goes back to the pool: it may free buffers beyond its usual
    /// size, which a long list made it take.
    fn idle(&self, reader: &mut Self::Reader) {
        let _ = reader;
    }
}

/// Entries or nodes per task when a source checks its arrays in parallel.
const CHECK_GRAIN: NonZeroUsize = NonZeroUsize::new(1 << 16).expect("non-zero");

/// Whether every target is below `n`.
pub(super) fn in_range(targets: &[u32], n: u32) -> bool {
    targets.is_empty() || targets.iter().fold(0, |m, &t| m.max(t)) < n
}

/// The first entry of the lists `first..` that names a node `>= n`, as an error.
pub(super) fn bad_target(
    first: u32,
    lists: impl Iterator<Item = impl AsRef<[u32]>>,
    n: u32,
) -> Error {
    for (v, list) in (first..).zip(lists) {
        if let Some(&target) = list.as_ref().iter().find(|&&t| t >= n) {
            return Error::Target { node: v, target };
        }
    }
    Error::Invalid("a list names a node outside the graph")
}

/// Checks CSR offsets over `entries` targets, in parallel: `n + 1` offsets with
/// `n < 2^32`, from 0 to `entries`, never decreasing, every degree below 2^32. Returns
/// `n`.
fn check_offsets(offsets: &[u64], entries: u64) -> Result<u32, Error> {
    let n = offsets
        .len()
        .checked_sub(1)
        .ok_or(Error::Invalid("offsets: none"))?;
    let n = u32::try_from(n).map_err(|_| Error::Invalid("offsets: 2^32 nodes or more"))?;
    if offsets[0] != 0 || offsets[ix(n.into())] != entries {
        return Err(Error::Invalid(
            "offsets: do not run from 0 to the number of entries",
        ));
    }
    let ok = par::map_ranges(offsets.len() - 1, CHECK_GRAIN, |r| {
        offsets[r.start..=r.end]
            .windows(2)
            .all(|w| w[0] <= w[1] && u32::try_from(w[1] - w[0]).is_ok())
    });
    if ok.into_iter().all(|x| x) {
        Ok(n)
    } else {
        Err(Error::Invalid(
            "offsets: decrease, or a degree is 2^32 or more",
        ))
    }
}

/// An array of a [`Raw`]: borrowed, or owned in one segment of the budget's pages.
#[derive(Debug)]
enum Array<'a, T> {
    Borrowed(&'a [T]),
    Owned(NodeArray<T>),
}

impl<T> Array<'_, T> {
    #[inline]
    fn get(&self) -> &[T] {
        match self {
            Self::Borrowed(s) => s,
            // One segment, checked when the array was made: `Part::list_unchecked` relies
            // on the whole array.
            Self::Owned(v) => v.as_slice().expect("an owned array in one segment"),
        }
    }

    fn held(&self) -> u64 {
        match self {
            Self::Borrowed(_) => 0,
            Self::Owned(v) => v.reserved_bytes(),
        }
    }
}

/// A graph as raw offsets and targets in memory: `n + 1` offsets, and the targets in
/// parts that end at list ends. Borrowed slices are one part ([`new`](Self::new)). An
/// owned copy is the decode tier of ADR 0004, which the planner builds for a session of
/// repeated traversals ([`decode`](Raw::decode)), or a materialized
/// [`View`](super::View) ([`copy`](Raw::copy)). Its arrays come from the budget's pages,
/// each part one segment (ADR 0002): one part on 64-bit targets.
#[derive(Debug)]
pub struct Raw<'a> {
    /// `n + 1` entry offsets, never decreasing, from 0 to the number of entries: checked
    /// by every constructor.
    offsets: Array<'a, u64>,
    /// The first node of each part, and the part's targets: the lists of its nodes up to
    /// the first node of the next part. Checked when made: every target is below `n`.
    parts: Vec<(u32, Array<'a, u32>)>,
    n: u32,
}

impl<'a> Raw<'a> {
    /// Checks the arrays, in parallel, and wraps them: `offsets` must be a CSR over
    /// `targets`, and every target below the node count.
    ///
    /// Over a memory map, the soundness of the unchecked reads of the drivers relies also
    /// on the invariant of `everygraph-io`: no writer changes a mapped file.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] or [`Error::Target`] for the first problem found.
    pub fn new(offsets: &'a [u64], targets: &'a [u32]) -> Result<Self, Error> {
        let n = check_offsets(offsets, targets.len() as u64)?;
        let ok = par::map_ranges(targets.len(), CHECK_GRAIN, |r| in_range(&targets[r], n));
        if !ok.into_iter().all(|x| x) {
            let lists = (0..n).map(|v| {
                let v = ix(v.into());
                &targets[ix(offsets[v])..ix(offsets[v + 1])]
            });
            return Err(bad_target(0, lists, n));
        }
        Ok(Self {
            offsets: Array::Borrowed(offsets),
            parts: vec![(0, Array::Borrowed(targets))],
            n,
        })
    }
}

impl Raw<'static> {
    /// Entries of one part of an owned copy: one segment of targets (ADR 0002), so a
    /// copy has one part on 64-bit targets and parts of 1 GiB on wasm32.
    pub const PART_ENTRIES: u64 = MAX_SEGMENT_BYTES / 4;

    /// Decodes the whole of `adjacency` into arrays reserved against `memory`, part by
    /// part, each in parallel, and checks that every target is a node.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`] if the copy does not fit the budget; [`Error::Invalid`] for
    /// more nodes than one segment of offsets holds or a list longer than a part;
    /// [`Error::Decode`] or [`Error::Target`] for a damaged adjacency.
    pub fn decode(adjacency: &Adjacency<'_>, memory: &Memory) -> Result<Self, Error> {
        Self::decode_in_parts(adjacency, memory, Self::PART_ENTRIES)
    }

    /// As [`decode`](Self::decode), with parts of at most `part_entries` entries.
    pub(super) fn decode_in_parts(
        adjacency: &Adjacency<'_>,
        memory: &Memory,
        part_entries: u64,
    ) -> Result<Self, Error> {
        let index = adjacency.index();
        let n = index.nodes();
        let entry = |v: u32| index.entry_offset(NodeId::new(v)).get();
        // Written by the decode, after the first, which is 0.
        let mut offsets = owned_offsets(memory, n, |_| 0)?;
        let mut parts = Vec::new();
        for nodes in cut(n, entry, part_entries)? {
            let at = offsets
                .as_mut_slice()
                .ok_or(Error::Invalid("one segment"))?;
            let base = entry(nodes.start);
            let mut targets = owned_part(memory, entry(nodes.end) - base)?;
            let out = one_part(&mut targets)?;
            let ends = &mut at[ix(nodes.start.into()) + 1..=ix(nodes.end.into())];
            adjacency.decode_lists(nodes.clone(), ends, out)?;
            let end = at[ix(nodes.end.into())];
            assert_eq!(end, base + out.len() as u64, "the lists of a part fill it");
            let ok = par::map_ranges(out.len(), CHECK_GRAIN, |r| in_range(&out[r], n));
            if !ok.into_iter().all(|x| x) {
                let lists = nodes.clone().map(|v| {
                    let v = ix(v.into());
                    &out[ix(at[v] - base)..ix(at[v + 1] - base)]
                });
                return Err(bad_target(nodes.start, lists, n));
            }
            par::advance(out.len() as u64);
            parts.push((nodes.start, Array::Owned(targets)));
        }
        let at = offsets.as_slice().ok_or(Error::Invalid("one segment"))?;
        check_offsets(at, index.entries())?;
        Ok(Self {
            offsets: Array::Owned(offsets),
            parts,
            n,
        })
    }

    /// Copies the lists of any `source` into arrays reserved against `memory`, part by
    /// part, each read in parallel by tasks of about 2^16 entries, and checks that every
    /// target is a node. This materializes a [`View`](super::View).
    ///
    /// # Errors
    ///
    /// As [`decode`](Self::decode); [`Error::Invalid`] for a list of another length
    /// than the source's offsets say; the source's errors.
    ///
    /// # Panics
    ///
    /// If `source` breaks the contract of [`Source`].
    pub fn copy<S: Source>(source: &S, memory: &Memory) -> Result<Self, Error> {
        let n = source.nodes();
        let offsets = owned_offsets(memory, n, |v| source.entry_offset(v))?;
        let at = offsets.as_slice().ok_or(Error::Invalid("one segment"))?;
        check_offsets(at, source.entries())?;
        let mut parts = Vec::new();
        for nodes in Self::parts(at)? {
            let entries = at[ix(nodes.end.into())] - at[ix(nodes.start.into())];
            let mut targets = owned_part(memory, entries)?;
            let out = one_part(&mut targets)?;
            super::view::by_chunks(out, at, nodes.clone(), |task, rows| {
                let mut reader = source.reader(memory, 8192, 1024)?;
                source.begin_task(&mut reader, task.clone());
                let task_base = at[ix(task.start.into())];
                let mut wrong = false;
                source.scan(
                    &mut reader,
                    task,
                    |_| true,
                    |v, _, list| {
                        let v = ix(v.into());
                        let (a, b) = (ix(at[v] - task_base), ix(at[v + 1] - task_base));
                        match rows.get_mut(a..b) {
                            Some(dst) if dst.len() == list.len() => dst.copy_from_slice(list),
                            _ => wrong = true,
                        }
                    },
                )?;
                if wrong {
                    Err(Error::Invalid(
                        "a list of another length than its offsets say",
                    ))
                } else {
                    Ok(())
                }
            })?;
            if !in_range(out, n) {
                return Err(Error::Invalid(
                    "a copied list names a node outside the graph",
                ));
            }
            parts.push((nodes.start, Array::Owned(targets)));
        }
        Ok(Self {
            offsets: Array::Owned(offsets),
            parts,
            n,
        })
    }

    /// The node ranges of the parts of an owned copy whose entry offsets are `offsets`:
    /// each part ends at a list end and holds at most
    /// [`PART_ENTRIES`](Self::PART_ENTRIES) entries.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a list longer than a part, or offsets that are not a CSR's.
    pub fn parts(offsets: &[u64]) -> Result<Vec<Range<u32>>, Error> {
        let n = u32::try_from(offsets.len().saturating_sub(1))
            .map_err(|_| Error::Invalid("offsets: 2^32 nodes or more"))?;
        cut(n, |v| offsets[ix(v.into())], Self::PART_ENTRIES)
    }
}

impl Raw<'_> {
    /// Bytes it holds of its budget: 0 for borrowed arrays.
    #[must_use]
    pub fn held(&self) -> u64 {
        self.offsets.held() + self.parts.iter().map(|(_, t)| t.held()).sum::<u64>()
    }

    /// The first entry and the list of `v`.
    ///
    /// # Panics
    ///
    /// If `v` is not a node.
    #[inline]
    pub(super) fn get(&self, v: u32) -> (u64, &[u32]) {
        assert!(v < self.n, "node {v} outside the graph");
        self.part(self.part_of(v)).list(v)
    }

    /// The index of the part that holds the list of node `v`.
    #[inline]
    fn part_of(&self, v: u32) -> usize {
        if self.parts.len() == 1 {
            0
        } else {
            self.parts
                .partition_point(|(first, _)| *first <= v)
                .saturating_sub(1)
        }
    }

    /// Part `i` of the targets.
    #[inline]
    fn part(&self, i: usize) -> Part<'_> {
        let at = self.offsets.get();
        let (first, targets) = &self.parts[i];
        Part {
            at,
            nodes: *first..self.parts.get(i + 1).map_or(self.n, |(next, _)| *next),
            base: at[ix((*first).into())],
            targets: targets.get(),
        }
    }
}

/// One part of a [`Raw`]: the lists of `nodes`, which are `targets`, the entries from
/// `base` on.
struct Part<'s> {
    /// The offsets of the whole graph.
    at: &'s [u64],
    nodes: Range<u32>,
    base: u64,
    targets: &'s [u32],
}

impl<'s> Part<'s> {
    /// The first entry and the list of `v`.
    ///
    /// # Panics
    ///
    /// If `v` is not a node of the part.
    #[inline]
    fn list(&self, v: u32) -> (u64, &'s [u32]) {
        assert!(self.nodes.contains(&v), "node {v} outside the graph");
        // SAFETY: `v` is a node of the part, checked above.
        unsafe { self.list_unchecked(v) }
    }

    /// As [`list`](Self::list), without the check.
    ///
    /// # Safety
    ///
    /// `v` is a node of the part.
    #[inline]
    unsafe fn list_unchecked(&self, v: u32) -> (u64, &'s [u32]) {
        let v = ix(v.into());
        // The offsets have `n + 1` elements and never decrease (`check_offsets` in every
        // constructor), and the part's targets are the entries
        // `at[nodes.start]..at[nodes.end]` (`Raw::new`, `decode`, `copy`), with
        // `nodes.end <= n`. An owned array is one segment, checked when made, so
        // `Array::get` gives it whole. So, with `nodes.start <= v < nodes.end` (the
        // caller's promise), `v + 1 <= n` and
        // `base <= at[v] <= at[v + 1] <= base + targets.len()`.
        // SAFETY: `v < n`, as above.
        let a = *unsafe { self.at.get_unchecked(v) };
        // SAFETY: `v + 1 <= n`, as above.
        let b = *unsafe { self.at.get_unchecked(v + 1) };
        // SAFETY: `base <= a <= b <= base + targets.len()`, as above.
        let list = unsafe {
            self.targets
                .get_unchecked(ix(a - self.base)..ix(b - self.base))
        };
        (a, list)
    }
}

/// `n + 1` offsets, `offset(v)` for each `v` in `0..=n`, in one segment reserved
/// against `memory`, filled in parallel.
fn owned_offsets(
    memory: &Memory,
    n: u32,
    offset: impl Fn(u32) -> u64 + Send + Sync,
) -> Result<NodeArray<u64>, Error> {
    let offsets = NodeArray::try_from_fn(memory, "raw copy offsets", ix(n.into()) + 1, |v| {
        offset(u32::try_from(v).expect("a node or the end"))
    })?;
    offsets
        .as_slice()
        .ok_or(Error::Invalid("raw copy: offsets longer than one segment"))?;
    Ok(offsets)
}

/// Room for the `entries` targets of a part, reserved against `memory`.
fn owned_part(memory: &Memory, entries: u64) -> Result<NodeArray<u32>, Error> {
    let part = NodeArray::try_from_fn(memory, "raw copy of the edges", ix(entries), |_| 0);
    part.map_err(Error::from)
}

/// The targets of a part, as one segment.
fn one_part(targets: &mut NodeArray<u32>) -> Result<&mut [u32], Error> {
    targets
        .as_mut_slice()
        .ok_or(Error::Invalid("raw copy: a part longer than one segment"))
}

/// The node ranges into which the `n` lists that start at the entries `offset` gives, cut at
/// list ends, hold at most `part_entries` entries each.
fn cut(n: u32, offset: impl Fn(u32) -> u64, part_entries: u64) -> Result<Vec<Range<u32>>, Error> {
    let mut parts = Vec::new();
    let mut start = 0;
    while start < n {
        let limit = offset(start).saturating_add(part_entries);
        // The last list end within the limit.
        let (mut end, mut last) = (start, n);
        while end < last {
            let middle = last - (last - end) / 2;
            if offset(middle) <= limit {
                end = middle;
            } else {
                last = middle - 1;
            }
        }
        if end == start {
            return Err(Error::Invalid("raw copy: a list longer than one part"));
        }
        parts.push(start..end);
        start = end;
    }
    Ok(parts)
}

impl sealed::Sealed for Raw<'_> {}

// SAFETY: every target is below `n`, checked when the value is made (`new`, `decode`,
// `copy`) on the memory the lists are handed out from. The arrays never change after:
// borrowed arrays are shared borrows (over a memory map, with the invariant of
// `everygraph-io` that no writer changes a mapped file), and owned ones are private and
// never lent mutably. `scan` and `lists` call back only with nodes they were given;
// `Part::list` panics for a node outside its part, and so above `n`.
unsafe impl Source for Raw<'_> {
    type Reader = ();

    fn nodes(&self) -> u32 {
        self.n
    }

    fn entry_offset(&self, v: u32) -> u64 {
        self.offsets.get()[ix(v.into())]
    }

    fn in_memory(&self) -> bool {
        true
    }

    fn list_bytes(&self, _: u64, _: u64, _: usize) -> u64 {
        0
    }

    fn reader(&self, _: &Memory, _: usize, _: usize) -> Result<(), Error> {
        Ok(())
    }

    #[inline]
    fn scan(
        &self,
        (): &mut (),
        nodes: Range<u32>,
        filter: impl Fn(u32) -> bool,
        mut f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error> {
        if nodes.is_empty() {
            return Ok(());
        }
        // The lists of each part are read without a check per node: the nodes of a run
        // are checked once to lie in its part.
        let (mut i, mut v) = (self.part_of(nodes.start), nodes.start);
        while v < nodes.end {
            let part = self.part(i);
            let end = nodes.end.min(part.nodes.end);
            assert!(part.nodes.start <= v, "node {v} outside the graph");
            for u in (v..end).filter(|&u| filter(u)) {
                // SAFETY: `part.nodes.start <= v <= u < end <= part.nodes.end`.
                let (first, list) = unsafe { part.list_unchecked(u) };
                f(u, first, list);
            }
            (i, v) = (i + 1, end);
        }
        Ok(())
    }

    fn lists(
        &self,
        (): &mut (),
        nodes: &[u32],
        mut f: impl FnMut(u32, u64, &[u32]),
    ) -> Result<(), Error> {
        let Some(&start) = nodes.first() else {
            return Ok(());
        };
        let mut part = self.part(self.part_of(start));
        for &v in nodes {
            if !part.nodes.contains(&v) {
                part = self.part(self.part_of(v));
            }
            let (first, list) = part.list(v);
            f(v, first, list);
        }
        Ok(())
    }

    fn list<'r>(&'r self, (): &'r mut (), v: u32) -> Result<(u64, &'r [u32]), Error> {
        Ok(self.get(v))
    }
}
