// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The search of the nodes (§ 5.7): the names of all nodes in their order, cut into pages, and the
//! levels of pages above them.
//!
//! Each task sorts the names of a range of nodes into runs, which wait in memory, or in the
//! scratch space where they have no room there. Then all runs are merged at once. What the runs
//! are depends on the threads and on the budget; the order of the names does not, and the pages
//! are cut by it alone.

use std::cmp::Ordering;
use std::num::NonZeroUsize;
use std::sync::{Mutex, PoisonError};

use everygraph_core::{
    ByteSink, Memory, MemoryError, NodeArray, Rounding, SegVec, index, leb128, par, usize_of, widen,
};

use super::frame::id;
use super::links::chunk;
use super::runs::{BUFFER, Scratch, buffer, held, locked};
use super::{BuildError, Name, Stop, go_on, invalid};
use crate::array::{array, whole_mut};
use crate::egmap::search::page::{Filling, Of, bound, shared};
use crate::egmap::search::{self, LONGEST, PAGE, cut, level};
use crate::egmap::write::{array_bytes, next_int};
use crate::egmap::{EgmapError, Element, MapWriter, Values};

/// The least bytes that a task sorts at once, if there are so many.
const WINDOW: u64 = 1 << 20;
/// The most ranges of nodes that are counted at once, and the least nodes of one.
const RANGES: usize = 64;
const NODES: usize = 1 << 14;
/// The bytes beside a text where a task gathers it: its length; and those of its [`Entry`].
const LENGTH: usize = 2;
const ENTRY: u64 = widen(size_of::<Entry>());
/// The most bytes beside a text in a run: its length, what it shares, and its node.
const CODED: usize = 2 + 2 + 4;
/// The bits of the bytes of a segment of [`Bounds`].
const BOUNDS_BITS: u32 = 16;

/// The names of a map, counted, and how they are sorted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Names {
    nodes: usize,
    /// The bytes of the longest text, and of all of them in runs, at most.
    longest: usize,
    pub(super) runs: u64,
    /// The bytes of the pages without what each has for itself, at most.
    pages: u64,
    /// The ranges of nodes, one for each task, and the bytes that a task has for the texts.
    tasks: usize,
    texts: usize,
}

/// How many names have each length, and which bytes are in one. A task has its own on its stack.
struct Lengths {
    names: [u64; LONGEST + 1],
    has: [bool; 1 << 8],
}

impl Lengths {
    fn none() -> Self {
        Self {
            names: [0; LONGEST + 1],
            has: [false; 1 << 8],
        }
    }

    fn of(names: &Name<'_>, stop: &Stop<'_>, nodes: usize) -> Result<Self, BuildError> {
        let grain = NonZeroUsize::new(nodes.div_ceil(RANGES).max(NODES));
        let grain = grain.unwrap_or(NonZeroUsize::MIN);
        let all = Mutex::new(Self::none());
        let parts = par::map_ranges(nodes, grain, |range| {
            go_on(stop)?;
            let (mut own, mut name) = (Self::none(), String::new());
            for node in range {
                name.clear();
                names(id(node), &mut name)?;
                let text = cut(&name);
                own.names[text.len()] += 1;
                text.bytes().for_each(|b| own.has[usize::from(b)] = true);
            }
            let mut all = locked(&all);
            let names = all.names.iter_mut().zip(own.names);
            names.for_each(|(a, b)| *a += b);
            all.has.iter_mut().zip(own.has).for_each(|(a, b)| *a |= b);
            Ok::<_, BuildError>(())
        });
        parts.into_iter().collect::<Result<(), _>>()?;
        Ok(all.into_inner().unwrap_or_else(PoisonError::into_inner))
    }

    /// The sum of `f` of the length of each name.
    fn sum(&self, f: impl Fn(u64) -> u64) -> u64 {
        let all = (0..).zip(&self.names);
        all.map(|(len, &names)| names * f(len)).sum()
    }

    /// The most bytes of the texts in their order when each has only what the one before it does
    /// not begin with: two names never write the same beginning, and of one byte more there are at
    /// most as many times more as there are bytes.
    fn unshared(&self) -> u64 {
        let bytes = widen(self.has.iter().filter(|&&has| has).count());
        let (mut longer, mut beginnings, mut sum) = (self.names.iter().sum::<u64>(), 1_u64, 0);
        for names in &self.names[..LONGEST] {
            longer -= names;
            beginnings = beginnings.saturating_mul(bytes);
            sum += longer.min(beginnings);
        }
        sum
    }
}

/// The bytes of `n` as an integer of 7 bits a byte.
fn width(n: u64) -> u64 {
    u64::from((n | 1).ilog2() / 7 + 1)
}

impl Names {
    /// Those of `nodes` nodes, more than none, for `workers` threads.
    pub(super) fn count(
        names: &Name<'_>,
        stop: &Stop<'_>,
        nodes: usize,
        workers: u64,
    ) -> Result<Self, BuildError> {
        let lengths = Lengths::of(names, stop, nodes)?;
        let all = widen(nodes);
        let longest = lengths.names.iter().rposition(|&names| names > 0);
        let texts = lengths.sum(|len| len + widen(LENGTH));
        // As much for the threads that sort as for the buffers of the runs that are merged.
        let mut window = WINDOW;
        let tasks = loop {
            let tasks = (texts + ENTRY * all).div_ceil(window);
            if tasks * widen(BUFFER) <= workers * window {
                break index(tasks);
            }
            window *= 2;
        };
        // A step to another node is at most twice as large as the nodes are many.
        let pages = lengths.sum(|len| 2 * width(len)) + width(2 * all) * all;
        Ok(Self {
            nodes,
            longest: longest.unwrap_or(0),
            runs: lengths.sum(|len| len + 2 * width(len) + 4),
            pages: lengths.unshared() + pages,
            tasks,
            // With this much, a task has no text left for a second run, or has written its share.
            texts: index(texts.div_ceil(widen(tasks))) + LENGTH + LONGEST,
        })
    }

    /// The most runs: one more than each time that a task is full.
    fn most_runs(&self) -> usize {
        2 * self.tasks
    }

    /// The pages of names and those of all levels, at most.
    fn most_pages(&self) -> [u64; 2] {
        search::pages(widen(self.nodes), self.pages, self.longest)
    }

    /// The bytes of the arrays in the file, at most.
    pub(super) fn file_bytes(&self) -> u64 {
        let [_, all] = self.most_pages();
        search::file_bytes(all)
    }

    /// The bytes of the runs in memory, and what it holds at most on `workers` threads beside them,
    /// and with them in the scratch space. The list of the runs, and a page with its parts, are in
    /// the room that every stage has for a thread: of 10^12 bytes of names there are a few thousand
    /// runs.
    pub(super) fn bytes(&self, workers: u64, rounding: Rounding) -> [u64; 3] {
        let runs = widen(self.most_runs());
        // Every stage has room for an array.
        let array = array_bytes(0, 4, chunk(Element::U32));
        let [held, spilled] = [false, true].map(|spills| {
            let merged = self.merged(spills).iter().sum::<u64>();
            self.sorted(workers, spills).max(merged - array)
        });
        [
            self.runs + rounding.most_of(runs, self.runs),
            held,
            spilled + rounding.most_of(runs, runs * widen(BUFFER)),
        ]
    }

    /// What `workers` threads gather for their runs, and those that they write where `spills`.
    fn sorted(&self, workers: u64, spills: bool) -> u64 {
        let nodes = widen(self.nodes.div_ceil(self.tasks));
        let texts = widen(self.texts);
        let coded = texts + widen(CODED - LENGTH) * nodes;
        let gathered = ENTRY * nodes + texts;
        workers.min(widen(self.tasks)) * (gathered + if spills { coded } else { 0 })
    }

    /// What the merge holds beside the runs: a name and, where `spills`, a buffer of each; the bounds
    /// of the pages; and the array that it writes.
    fn merged(&self, spills: bool) -> [u64; 3] {
        let [first, all] = self.most_pages();
        let run = size_of::<Cursor>() + if spills { BUFFER } else { 0 };
        [
            widen(self.most_runs() * run),
            all * widen(Bounds::RECORD + self.longest) + (3 << BOUNDS_BITS),
            // With the index of `search.0` while it doubles. That of a level above has at most a
            // third of its pages, and has room there beside the one below it.
            array_bytes(first * u64::from(PAGE), 1, PAGE),
        ]
    }

    /// Writes `search.*` with the names that `names` gives, through `scratch` if there is one.
    pub(super) fn write<K: ByteSink, T: ByteSink + Send>(
        &self,
        names: &Name<'_>,
        stop: &Stop<'_>,
        memory: &Memory,
        writer: &mut MapWriter<K>,
        scratch: Option<&mut T>,
    ) -> Result<(), BuildError> {
        let mut scratch = scratch.map(Scratch::new);
        let runs = self.runs(names, stop, memory, scratch.as_mut())?;
        let merge = Merge::new(runs, memory, scratch.as_ref())?;
        let mut below = names_of(merge, stop, memory, writer)?;
        for k in 1.. {
            if below.1.len() <= 2 {
                break;
            }
            below = index_of(k, below, memory, writer)?;
        }
        Ok(())
    }

    /// The names in runs, each in the order of the search, which `scratch` has if there is one.
    fn runs<T: ByteSink + Send>(
        &self,
        names: &Name<'_>,
        stop: &Stop<'_>,
        memory: &Memory,
        scratch: Option<&mut Scratch<&mut T>>,
    ) -> Result<Vec<Run>, BuildError> {
        let scratch = scratch.map(Mutex::new);
        let grain = NonZeroUsize::new(self.nodes.div_ceil(self.tasks));
        let parts = par::map_ranges(self.nodes, grain.unwrap_or(NonZeroUsize::MIN), |range| {
            go_on(stop)?;
            let mut gathered = Gathered::new(memory, range.len(), self.texts)?;
            let (mut runs, mut name) = (Vec::new(), String::new());
            for node in range {
                name.clear();
                names(id(node), &mut name)?;
                let text = cut(&name).as_bytes();
                if gathered.texts.len() + LENGTH + text.len() > self.texts {
                    runs.push(gathered.run(scratch.as_ref())?);
                }
                gathered.push(text, id(node))?;
            }
            runs.push(gathered.run(scratch.as_ref())?);
            Ok::<_, BuildError>(runs)
        });
        let mut runs = Vec::new();
        for part in parts {
            runs.append(&mut part?);
        }
        Ok(runs)
    }
}

/// The bounds of the pages of a level, and where each starts and ends.
type Level = (Bounds, SegVec<u64>);

/// Writes level 0, of the names that `merge` gives in their order.
fn names_of<K: ByteSink, T: ByteSink>(
    mut merge: Merge<'_, T>,
    stop: &Stop<'_>,
    memory: &Memory,
    writer: &mut MapWriter<K>,
) -> Result<Level, BuildError> {
    let mut pages = Pages::new(0, memory, writer)?;
    while let Some((text, node)) = merge.first() {
        if !pages.page.name(text, node) {
            go_on(stop)?;
            let last = pages.page.last();
            let of = Of::Names { more: last == text };
            let bound = Vec::from(bound(last, text));
            pages.turn(&bound, of, false)?;
            pages.page.name(text, node);
        }
        pages.names += 1;
        merge.next()?;
    }
    let bound = Vec::from(pages.page.last());
    pages.turn(&bound, Of::Names { more: false }, true)?;
    pages.end()
}

/// Writes level `k`, of the level below it.
fn index_of<K: ByteSink>(
    k: usize,
    (bounds, ends): Level,
    memory: &Memory,
    writer: &mut MapWriter<K>,
) -> Result<Level, BuildError> {
    let mut pages = Pages::new(k, memory, writer)?;
    let mut starts = ends.iter().copied();
    let (mut child, mut start) = (0, starts.next().unwrap_or(0));
    let mut end = start;
    let mut of = Of::Pages { child, start };
    bounds.each(|bound, names| {
        (start, end) = (end, starts.next().unwrap_or(end));
        if !pages.page.page(bound, end - start, names) {
            let last = Vec::from(pages.page.last());
            pages.turn(&last, of, false)?;
            of = Of::Pages { child, start };
            pages.page.page(bound, end - start, names);
        }
        child += 1;
        pages.names += names;
        Ok(())
    })?;
    let last = Vec::from(pages.page.last());
    pages.turn(&last, of, true)?;
    pages.end()
}

/// A level of the search being written.
struct Pages<'w, K: ByteSink> {
    writer: &'w mut MapWriter<K>,
    page: Filling,
    /// The names in the page or below it, and those before them.
    names: u64,
    before: u64,
    bounds: Bounds,
    out: Vec<u8>,
}

impl<'w, K: ByteSink> Pages<'w, K> {
    fn new(k: usize, memory: &Memory, writer: &'w mut MapWriter<K>) -> Result<Self, BuildError> {
        writer.begin_array(&level(k), Element::U8, PAGE)?;
        Ok(Self {
            writer,
            page: Filling::new(PAGE),
            names: 0,
            before: 0,
            bounds: Bounds(SegVec::with_segment_bits(memory, "map names", BOUNDS_BITS)),
            out: Vec::new(),
        })
    }

    /// Writes the page, whose bound is `bound`, and starts the next one.
    fn turn(&mut self, bound: &[u8], of: Of, last: bool) -> Result<(), BuildError> {
        self.page.take(self.before, of, last, &mut self.out);
        self.writer.write_values(Values::U8(&self.out))?;
        self.bounds.push(bound, self.names)?;
        self.before += std::mem::take(&mut self.names);
        Ok(())
    }

    /// The bounds of its pages, and where they start and end in the array.
    fn end(self) -> Result<(Bounds, SegVec<u64>), BuildError> {
        Ok((self.bounds, self.writer.end_pages()?))
    }
}

/// The bound of each page of a level, and its names.
struct Bounds(SegVec<u8>);

impl Bounds {
    /// The most bytes beside a bound.
    const RECORD: usize = 2 + 5;

    fn push(&mut self, bound: &[u8], names: u64) -> Result<(), MemoryError> {
        for n in [widen(bound.len()), names] {
            let mut room = [0; leb128::MAX_BYTES];
            self.0.try_extend_from_slice(leb128::encode(n, &mut room))?;
        }
        self.0.try_extend_from_slice(bound)
    }

    fn each(
        &self,
        mut f: impl FnMut(&[u8], u64) -> Result<(), BuildError>,
    ) -> Result<(), BuildError> {
        let mut bytes = self.0.iter().copied();
        let mut bound = Vec::new();
        while let Some(len) = next_int(&mut bytes) {
            let names = next_int(&mut bytes).unwrap_or(0);
            bound.clear();
            bound.extend(bytes.by_ref().take(index(len)));
            f(&bound, names)?;
        }
        Ok(())
    }
}

/// The first bytes of a text as a number that has their order; what they do not tell apart, the
/// text does.
fn beginning(text: &[u8]) -> u64 {
    let mut first = [0; 8];
    first.iter_mut().zip(text).for_each(|(to, &b)| *to = b);
    u64::from_be_bytes(first)
}

/// A name of the gathered: where its text is, after its length.
#[derive(Clone, Copy)]
struct Entry {
    beginning: u64,
    at: u32,
    node: u32,
}

/// The names that a task gathers for a run.
struct Gathered {
    memory: Memory,
    texts: SegVec<u8>,
    entries: SegVec<Entry>,
}

impl Gathered {
    fn new(memory: &Memory, names: usize, bytes: usize) -> Result<Self, MemoryError> {
        let mut texts = SegVec::new(memory, "map names");
        let mut entries = SegVec::new(memory, "map names");
        texts.try_reserve(bytes)?;
        entries.try_reserve(names)?;
        Ok(Self {
            memory: memory.clone(),
            texts,
            entries,
        })
    }

    fn push(&mut self, text: &[u8], node: u32) -> Result<(), MemoryError> {
        self.entries.try_push(Entry {
            beginning: beginning(text),
            at: id(self.texts.len()),
            node,
        })?;
        let len = u16::try_from(text.len()).unwrap_or(u16::MAX);
        self.texts.try_extend_from_slice(&len.to_le_bytes())?;
        self.texts.try_extend_from_slice(text)
    }

    /// Its names in their order as a run, which `scratch` has if there is one. It is empty then.
    fn run<K: ByteSink>(
        &mut self,
        scratch: Option<&Mutex<&mut Scratch<K>>>,
    ) -> Result<Run, BuildError> {
        let texts = held(&self.texts);
        let text = |entry: &Entry| {
            let (len, after) = texts[usize_of(entry.at)..].split_at(LENGTH);
            &after[..usize::from(u16::from_le_bytes([len[0], len[1]]))]
        };
        let entries = self.entries.as_mut_slice().unwrap_or_default();
        entries.sort_unstable_by(|a, b| {
            let first = a.beginning.cmp(&b.beginning);
            first
                .then_with(|| text(a).cmp(text(b)))
                .then(a.node.cmp(&b.node))
        });
        let mut bytes = 0;
        coded(entries.iter().map(|e| (text(e), e.node)), |part| {
            bytes += part.len();
            Ok(())
        })?;
        let mut run = buffer(&self.memory, bytes)?;
        coded(entries.iter().map(|e| (text(e), e.node)), |part| {
            run.try_extend_from_slice(part)
        })?;
        self.entries.clear();
        self.texts.clear();
        let Some(scratch) = scratch else {
            return Ok(Run {
                bytes: run,
                start: 0,
                end: 0,
            });
        };
        let mut scratch = locked(scratch);
        let start = scratch.take(widen(bytes));
        let written = scratch.sink.write_at(start, held(&run));
        written.map_err(EgmapError::from)?;
        Ok(Run {
            bytes: SegVec::new(&self.memory, "map runs"),
            start,
            end: start + widen(bytes),
        })
    }
}

/// Gives `f` the bytes of a run of `names`: for each the length of its text, how much it shares
/// with the one before it, its node, and the rest of its text.
fn coded<'t>(
    names: impl Iterator<Item = (&'t [u8], u32)>,
    mut f: impl FnMut(&[u8]) -> Result<(), MemoryError>,
) -> Result<(), MemoryError> {
    let mut last: &[u8] = &[];
    for (text, node) in names {
        let shared = shared(last, text);
        for n in [text.len(), shared] {
            f(leb128::encode(widen(n), &mut [0; leb128::MAX_BYTES]))?;
        }
        f(&node.to_le_bytes())?;
        f(&text[shared..])?;
        last = text;
    }
    Ok(())
}

/// Names in their order: the bytes that are in memory, and where the rest is in the scratch
/// space.
struct Run {
    bytes: SegVec<u8>,
    start: u64,
    end: u64,
}

/// The first name of a run that is not merged yet, and where the next is in its bytes.
struct Cursor {
    beginning: u64,
    node: u32,
    at: usize,
    len: usize,
    text: [u8; LONGEST],
}

impl Cursor {
    fn text(&self) -> &[u8] {
        &self.text[..self.len]
    }

    fn cmp(&self, other: &Self) -> Ordering {
        let first = self.beginning.cmp(&other.beginning);
        first
            .then_with(|| self.text().cmp(other.text()))
            .then(self.node.cmp(&other.node))
    }
}

/// The names of all runs in their order.
struct Merge<'s, K> {
    runs: Vec<Run>,
    cursors: NodeArray<Cursor>,
    /// The runs that have a name left, as a heap: none is before that at half its place.
    order: Vec<u32>,
    scratch: Option<&'s Scratch<K>>,
}

impl<'s, K: ByteSink> Merge<'s, K> {
    fn new(
        runs: Vec<Run>,
        memory: &Memory,
        scratch: Option<&'s Scratch<K>>,
    ) -> Result<Self, BuildError> {
        let none = |_| Cursor {
            beginning: 0,
            node: 0,
            at: 0,
            len: 0,
            text: [0; LONGEST],
        };
        let mut merge = Self {
            cursors: array(memory, "map runs", runs.len(), none)?,
            runs,
            order: Vec::new(),
            scratch,
        };
        for run in 0..merge.runs.len() {
            let Run { bytes, start, end } = &mut merge.runs[run];
            if start < end {
                *bytes = buffer(memory, BUFFER.min(index(*end - *start)))?;
            }
            if merge.read(run)? {
                merge.order.push(id(run));
            }
        }
        for place in (0..merge.order.len() / 2).rev() {
            merge.sink(place);
        }
        Ok(merge)
    }

    fn first(&self) -> Option<(&[u8], u32)> {
        let cursor = &self.cursors[usize_of(*self.order.first()?)];
        Some((cursor.text(), cursor.node))
    }

    /// Goes to the next name.
    fn next(&mut self) -> Result<(), BuildError> {
        let run = usize_of(self.order[0]);
        if !self.read(run)? {
            self.order.swap_remove(0);
        }
        self.sink(0);
        Ok(())
    }

    /// Moves the run at `place` of the heap down to where it is before those below it.
    fn sink(&mut self, mut place: usize) {
        let cursors = whole_mut(&mut self.cursors);
        let before = |a: u32, b: u32| cursors[usize_of(a)].cmp(&cursors[usize_of(b)]).is_lt();
        loop {
            let mut least = place;
            for below in [2 * place + 1, 2 * place + 2] {
                if below < self.order.len() && before(self.order[below], self.order[least]) {
                    least = below;
                }
            }
            if least == place {
                return;
            }
            self.order.swap(least, place);
            place = least;
        }
    }

    /// Reads the next name of run `run` into its cursor; false at its end.
    fn read(&mut self, run: usize) -> Result<bool, BuildError> {
        let Run { bytes, start, end } = &mut self.runs[run];
        let cursor = &mut whole_mut(&mut self.cursors)[run];
        let left = bytes.len() - cursor.at;
        if start < end && left < CODED + LONGEST {
            let scratch = self.scratch.ok_or_else(|| invalid("no scratch space"))?;
            let more = index(*end - *start).min(bytes.capacity() - left);
            if let Some(all) = bytes.as_mut_slice() {
                all.copy_within(cursor.at.., 0);
            }
            cursor.at = 0;
            bytes.try_resize(left + more, 0)?;
            let room = &mut bytes.as_mut_slice().unwrap_or_default()[left..];
            let read = scratch.sink.read_at(*start, room);
            read.map_err(EgmapError::from)?;
            *start += widen(more);
        }
        let bytes = held(bytes);
        if cursor.at == bytes.len() {
            return Ok(false);
        }
        let mut int = || leb128::read(bytes, &mut cursor.at).map_or(0, index);
        let (len, shared) = (int(), int());
        let (node, own) = bytes[cursor.at..].split_at(size_of::<u32>());
        cursor.node = everygraph_core::le::u32_at(node, 0);
        cursor.text[shared..len].copy_from_slice(&own[..len - shared]);
        cursor.at += node.len() + len - shared;
        cursor.len = len;
        cursor.beginning = beginning(&cursor.text[..len]);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, MemorySource};
    use everygraph_oracle::rng::SplitMix64;

    use super::*;
    use crate::egmap::MapInfo;

    /// `len` characters that nothing foresees.
    fn letters(rng: &mut SplitMix64, len: usize) -> String {
        let letter = |_| char::from_digit(u32::try_from(rng.next_u64() % 16).unwrap(), 16);
        (0..len).filter_map(letter).collect()
    }

    /// The runs, the pages of each level and the merge take what is counted, each on its own: in the
    /// whole of a stage a smaller one is behind a larger one. The names are such that each part has
    /// little to spare in one case.
    #[test]
    fn each_part_takes_no_more_than_is_counted() {
        let mut rng = SplitMix64::new(3);
        // None begins as another one does.
        let apart = (0..90).map(|i| char::from(b'!' + i).to_string().repeat(200));
        // Two pages, and the root above them.
        let two = (0..500).map(|_| letters(&mut rng, 40)).collect();
        // Where a page of 15 names ends, two begin alike up to the last letter, so that their bound
        // is as long as they are.
        let mut long: Vec<String> = Vec::new();
        for i in 0..30_000 {
            let own = match long.last() {
                Some(last) if i % 15 == 0 => format!("{}~", &last[..1023]),
                _ => format!("{i:05}{}", letters(&mut rng, 1019)),
            };
            long.push(own);
        }
        // What a name has beside its text is most of its bytes.
        let short = (0..100_000).map(|i| format!("{i:05}")).collect();
        let cases = [
            ("apart", apart.collect()),
            ("two", two),
            ("long", long),
            ("short", short),
        ];
        for (what, names) in cases {
            for spills in [false, true] {
                par::with_threads(NonZeroUsize::MIN, || take(what, &names, spills)).unwrap();
            }
        }
    }

    fn take(what: &str, texts: &[String], spills: bool) {
        // Nodes in another order than their names.
        let of = |v: u32| &texts[usize_of(v) * 7919 % texts.len()];
        let names: &Name<'_> = &|v, out| {
            out.push_str(of(v));
            Ok(())
        };
        let stop: &Stop<'_> = &|| false;
        let count = Names::count(names, stop, texts.len(), 1).unwrap();
        let ledger = |budget: &Arc<Budget>| Memory::from(Arc::clone(budget));
        let [sorting, merging] = [(); 2].map(|()| Arc::new(Budget::unlimited()));
        let mut scratch = spills.then(|| Scratch::new(MemorySource::new(Vec::new())));

        let mut sink = MemorySource::new(Vec::new());
        let mut lent = scratch
            .as_mut()
            .map(|scratch| Scratch::new(&mut scratch.sink));
        let runs = (count.runs(names, stop, &ledger(&sorting), lent.as_mut())).unwrap();
        let bytes = runs
            .iter()
            .map(|run| widen(run.bytes.len()) + run.end - run.start);
        let bytes = bytes.sum::<u64>();
        assert!(bytes <= count.runs, "{what}: {bytes} of {}", count.runs);
        assert!(runs.len() <= count.most_runs(), "{what}");
        let memory = ledger(&merging);
        // Of the whole stage: in memory the runs are beside it.
        let [in_memory, held, spilled] = count.bytes(1, memory.pages().rounding());
        let (most, beside) = if spills {
            (spilled, 0)
        } else {
            (held, in_memory)
        };
        assert!(
            sorting.peak() <= most + beside,
            "{what}: {} of {most} and {beside}",
            sorting.peak()
        );
        assert!(
            sorting.peak() <= count.sorted(1, spills) + if spills { 0 } else { count.runs },
            "{what}"
        );

        let mut writer = MapWriter::create(&mut sink, &memory, MapInfo::default()).unwrap();
        let merge = Merge::new(runs, &memory, lent.as_ref()).unwrap();
        let mut below = names_of(merge, stop, &memory, &mut writer).unwrap();
        let mut pages = vec![below.1.len() - 1];
        while pages.last() != Some(&1) {
            below = index_of(pages.len(), below, &memory, &mut writer).unwrap();
            pages.push(below.1.len() - 1);
        }
        // What the first level has to spare is not for those above it.
        let [first, all] = count.most_pages();
        let above = pages[1..].iter().sum::<usize>();
        assert!(
            widen(pages[0]) <= first && widen(above) <= all - first,
            "{what}: {pages:?} of {first} and {all} in all"
        );
        let array = array_bytes(0, 4, chunk(Element::U32));
        assert!(
            merging.peak() <= most + array,
            "{what}: {} of {most} and {array} for the merge",
            merging.peak()
        );
        // That of an array has three purposes: `map chunks`, `map chunk index`, `map compression`.
        let purposes = merging.report().purposes;
        for (part, most) in ["map runs", "map names", "map c"]
            .iter()
            .zip(count.merged(spills))
        {
            let of_part = purposes.iter().filter(|of| of.purpose.starts_with(part));
            let peak = of_part.map(|of| of.peak).sum::<u64>();
            assert!(
                peak > 0 && peak <= most,
                "{what}: {peak} of {most} for {part}"
            );
        }
    }
}
