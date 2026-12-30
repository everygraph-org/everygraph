// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The lists a query reads, the values of their pairs, and the per-thread [`Reader`].

use std::fmt;
use std::ops::{ControlFlow, Range};

use everygraph_core::{Memory, usize_of, widen};
use everygraph_kernels::edge_map::{Error, Source};
use everygraph_kernels::operation::{EntryValues, PairValues};

use crate::Direction;
use crate::seen::Seen;

/// What a row reports about the edges of one pair.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Value {
    pub edges: u64,
    pub weight: f64,
    pub first: i64,
    pub last: i64,
}

impl Value {
    /// Both directions of a pair of a directed graph, out first.
    fn and(self, other: Self) -> Self {
        Self {
            edges: self.edges + other.edges,
            weight: self.weight + other.weight,
            first: self.first.min(other.first),
            last: self.last.max(other.last),
        }
    }
}

/// Which columns rows carry beside the number of edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Has {
    pub weight: bool,
    pub time: bool,
}

impl Has {
    fn of(pairs: &PairValues<'_>) -> Self {
        Self {
            weight: pairs.weight.is_some(),
            time: pairs.times.is_some(),
        }
    }
}

/// Values that are read at once, of the entries of a run.
const VALUES: usize = 128;

/// Room for the values of a run.
type Values = [Value; VALUES];

/// The values of the entries of one list, asked for in rising order. They are read by runs: the
/// first has `next` entries, and one that follows the last twice as many.
struct ListValues<'a> {
    pairs: PairValues<'a>,
    has: Has,
    /// The first entry of the list, and its length.
    first: u64,
    degree: usize,
    /// The places in the list of the values read.
    read: Range<usize>,
    next: usize,
    values: &'a mut Values,
}

impl<'a> ListValues<'a> {
    fn new<S: Source>(
        side: &Side<'a, S>,
        values: &'a mut Values,
        v: u32,
        has: Has,
        next: usize,
    ) -> Self {
        Self {
            pairs: side.pairs,
            has,
            first: side.lists.entry_offset(v),
            degree: usize_of(side.lists.degree(v)),
            read: 0..0,
            next,
            values,
        }
    }

    /// The value of entry `i` of the list.
    fn at(&mut self, i: usize) -> Result<Value, Error> {
        if !self.read.contains(&i) {
            self.read(i)?;
        }
        Ok(self.values[i - self.read.start])
    }

    /// Reads the values from entry `i` on.
    fn read(&mut self, i: usize) -> Result<(), Error> {
        if i == self.read.end && i > 0 {
            self.next = (2 * self.next).min(VALUES);
        }
        let len = self.next.min(self.degree - i);
        let first = self.first + widen(i);
        let values = &mut self.values[..len];
        column(self.pairs.edges, first, 1, values, |v, x| v.edges = x)?;
        let weight = self.pairs.weight.filter(|_| self.has.weight);
        column(weight, first, 0.0, values, |v, x| v.weight = x)?;
        let times = self.pairs.times.filter(|_| self.has.time);
        column(times, first, [0; 2], values, |v, [first, last]| {
            (v.first, v.last) = (first, last);
        })?;
        self.read = i..i + len;
        Ok(())
    }
}

/// Has `set` take what `from` says of the entries from `first` on to each of `values`, or
/// `other` where it says nothing.
fn column<T: Copy>(
    from: Option<&dyn EntryValues<T>>,
    first: u64,
    other: T,
    values: &mut [Value],
    set: impl Fn(&mut Value, T),
) -> Result<(), Error> {
    let mut read = [other; VALUES];
    let read = &mut read[..values.len()];
    if let Some(from) = from {
        from.read(first, read)?;
    }
    for (value, &x) in values.iter_mut().zip(&*read) {
        set(value, x);
    }
    Ok(())
}

/// One adjacency.
struct Side<'a, S> {
    lists: &'a S,
    pairs: PairValues<'a>,
}

/// The lists of a graph for point queries: the out-adjacency (the lists of an
/// undirected graph) and, on a directed graph, the in-adjacency when the file holds
/// one, which `In`, `Both` and the undirected projection read.
pub struct QueryGraph<'a, S: Source> {
    out: Side<'a, S>,
    inn: Option<Side<'a, S>>,
    directed: bool,
}

impl<S: Source> fmt::Debug for QueryGraph<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Graph")
            .field("nodes", &self.nodes())
            .field("directed", &self.directed)
            .field("in_lists", &self.inn.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a, S: Source> QueryGraph<'a, S> {
    /// A graph that is `directed` or not: its out-lists `out`, and its in-lists `inn` if the
    /// file of a directed one holds them, with the values of the pairs of each.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if the in-lists have other nodes, entries or columns.
    pub fn new(
        (out, pairs): (&'a S, PairValues<'a>),
        inn: Option<(&'a S, PairValues<'a>)>,
        directed: bool,
    ) -> Result<Self, Error> {
        if let Some((inn, of_inn)) = &inn {
            if (inn.nodes(), inn.entries()) != (out.nodes(), out.entries()) {
                return Err(Error::Invalid(
                    "the in-lists do not have the nodes and entries of the out-lists",
                ));
            }
            if Has::of(of_inn) != Has::of(&pairs) || of_inn.edges.is_some() != pairs.edges.is_some()
            {
                return Err(Error::Invalid(
                    "the in-lists do not have the columns of the out-lists",
                ));
            }
        }
        Ok(Self {
            out: Side { lists: out, pairs },
            inn: inn.map(|(lists, pairs)| Side { lists, pairs }),
            directed,
        })
    }

    /// Nodes.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.out.lists.nodes()
    }

    /// Whether the graph is directed.
    #[must_use]
    pub(crate) fn is_directed(&self) -> bool {
        self.directed
    }

    /// A reader for one thread, whose buffers are held under `memory`, as the rows of
    /// its queries are.
    ///
    /// # Errors
    ///
    /// Its first buffers do not fit.
    pub fn reader(&self, memory: &Memory) -> Result<Reader<'_, 'a, S>, Error> {
        let make = |side: &Side<'a, S>| side.lists.reader(memory, BATCH, 1);
        Ok(Reader {
            graph: self,
            memory: memory.clone(),
            out: make(&self.out)?,
            inn: self.inn.as_ref().map(make).transpose()?,
            values: [[Value::default(); VALUES]; 2],
            seen: Some(Seen::new(memory)),
        })
    }

    /// The columns of its rows.
    pub(crate) fn has(&self) -> Has {
        Has::of(&self.out.pairs)
    }

    /// `direction` as this graph reads it: `Out` on an undirected graph.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for `In` and `Both` on a directed graph without in-lists.
    pub(crate) fn lists(&self, direction: Direction) -> Result<Direction, Error> {
        match direction {
            _ if !self.directed => Ok(Direction::Out),
            Direction::Out => Ok(Direction::Out),
            _ if self.inn.is_none() => Err(Error::Invalid(NO_IN_LISTS)),
            d => Ok(d),
        }
    }

    /// The checked node `v`.
    pub(crate) fn node(&self, v: u32) -> Result<u32, Error> {
        if v < self.nodes() {
            Ok(v)
        } else {
            Err(Error::Invalid("a node that the graph does not have"))
        }
    }

    /// The degree of `v` in `direction` (as [`lists`](Self::lists) gives it); for
    /// `Both`, out plus in, at least the distinct neighbours.
    pub(crate) fn degree(&self, v: u32, direction: Direction) -> u32 {
        let inn = || self.inn.as_ref().map_or(0, |s| s.lists.degree(v));
        match direction {
            Direction::Out => self.out.lists.degree(v),
            Direction::In => inn(),
            Direction::Both => self.out.lists.degree(v).saturating_add(inn()),
        }
    }

    /// Whether the lists of all `near` have fewer entries than that of `long`. Each counts
    /// [`FIRST_PART`] more, or from a disk about what is read in the time it takes to go to it.
    pub(crate) fn by_each(&self, near: &[u32], long: u32, direction: Direction) -> bool {
        let least = if self.out.lists.in_memory() {
            FIRST_PART
        } else {
            1 << 16
        };
        let mut left = u64::from(self.degree(long, direction));
        near.iter().all(|&u| {
            let cost = u64::from(self.degree(u, direction)) + widen(least);
            let fits = cost < left;
            left = left.saturating_sub(cost);
            fits
        })
    }
}

/// Why `In` and `Both` cannot be read.
pub(crate) const NO_IN_LISTS: &str =
    "this directed graph has no in-adjacency: its in-neighbours are not stored";

/// Entries a reader decodes at once, when it reads consecutive lists.
const BATCH: usize = 1 << 13;

/// What one thread needs to query a [`QueryGraph`]: its decode buffers. Every query is a
/// method; the rows it returns are held under the reader's memory.
pub struct Reader<'g, 'a, S: Source> {
    pub(crate) graph: &'g QueryGraph<'a, S>,
    pub(crate) memory: Memory,
    out: S::Reader,
    inn: Option<S::Reader>,
    /// The values of the entries of a list of each.
    values: [Values; 2],
    /// The nodes a query met, kept for the next; taken while a query runs.
    seen: Option<Seen>,
}

impl<S: Source> fmt::Debug for Reader<'_, '_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("graph", self.graph)
            .finish_non_exhaustive()
    }
}

impl<S: Source> Reader<'_, '_, S> {
    /// Runs `f` with the reader's set of nodes met, emptied for at most `most` nodes.
    pub(crate) fn with_seen<T>(
        &mut self,
        most: usize,
        f: impl FnOnce(&mut Self, &mut Seen) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut seen = self.seen.take().unwrap_or_else(|| Seen::new(&self.memory));
        let out = seen
            .begin(self.graph.nodes(), most)
            .and_then(|()| f(self, &mut seen));
        self.seen = Some(seen);
        out
    }

    /// Calls `f(u, value)` for the first `k` distinct neighbours `u` of `v` in
    /// `direction` (as [`QueryGraph::lists`] gives it), in graph order, with the columns of
    /// `want`; returns whether `v` has more. Under `Both` a pair's two directions are one
    /// row, and a kept loop counts once.
    pub(crate) fn gather(
        &mut self,
        v: u32,
        direction: Direction,
        k: usize,
        want: Has,
        mut f: impl FnMut(u32, Value) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let g = self.graph;
        let out = &g.out;
        let [values, of_inn] = &mut self.values;
        let Some((inn, reader)) = g.inn.as_ref().zip(self.inn.as_mut()) else {
            return one(out, (&mut self.out, values), v, k, want, f);
        };
        match direction {
            Direction::Out => one(out, (&mut self.out, values), v, k, want, f),
            Direction::In => one(inn, (reader, values), v, k, want, f),
            Direction::Both => {
                let mut of_out = ListValues::new(out, values, v, want, VALUES);
                let mut of_inn = ListValues::new(inn, of_inn, v, want, VALUES);
                let (lo, more_out) = head(out.lists, &mut self.out, v, k)?;
                let (li, more_in) = head(inn.lists, reader, v, k)?;
                let mut union = Union::new(lo, li, v);
                for (u, i, j) in union.by_ref().take(k) {
                    let value = match (i, j) {
                        (Some(i), Some(j)) => of_out.at(i)?.and(of_inn.at(j)?),
                        (Some(i), None) => of_out.at(i)?,
                        (None, Some(j)) => of_inn.at(j)?,
                        (None, None) => unreachable!("a node of the union is in a list"),
                    };
                    f(u, value)?;
                }
                Ok(more_out || more_in || !union.done())
            }
        }
    }

    /// Calls `f(u)` for each distinct neighbour `u` of `v` in `direction`, in graph
    /// order, until `f` breaks, and returns what it broke with. Each list is read in
    /// parts ([`Parts`]), only as far as `f` goes; the first part has `first` entries.
    /// Under `Both`, a node of both lists is given once.
    pub(crate) fn walk<B>(
        &mut self,
        v: u32,
        direction: Direction,
        first: usize,
        mut f: impl FnMut(u32) -> Result<ControlFlow<B>, Error>,
    ) -> Result<Option<B>, Error> {
        let g = self.graph;
        let Some((inn, reader)) = g.inn.as_ref().zip(self.inn.as_mut()) else {
            return walk_one(g.out.lists, &mut self.out, v, first, f);
        };
        match direction {
            Direction::Out => walk_one(g.out.lists, &mut self.out, v, first, f),
            Direction::In => walk_one(inn.lists, reader, v, first, f),
            Direction::Both => {
                let mut out_parts = Parts::new(g.out.lists, v, first);
                let mut in_parts = Parts::new(inn.lists, v, first);
                let (mut lo, mut li): (&[u32], &[u32]) = (&[], &[]);
                loop {
                    if lo.is_empty() {
                        lo = out_parts.next(g.out.lists, &mut self.out)?;
                    }
                    if li.is_empty() {
                        li = in_parts.next(inn.lists, reader)?;
                    }
                    let (a, b) = (lo.first().copied(), li.first().copied());
                    let Some(u) = a.into_iter().chain(b).min() else {
                        return Ok(None);
                    };
                    lo = &lo[usize::from(a == Some(u))..];
                    li = &li[usize::from(b == Some(u))..];
                    if let ControlFlow::Break(x) = f(u)? {
                        return Ok(Some(x));
                    }
                }
            }
        }
    }

    /// Calls `f(i, value)` for each node `targets[i]` that is in the list of `v` in
    /// `direction`, with the value of its entry there; under `Both` for its entry in each of
    /// the two lists, the out-list first. The targets rise, each once. The shorter of a list
    /// and the targets is looked up in the other ([`common`]), and the list is read in parts,
    /// only as far as the last target.
    pub(crate) fn search(
        &mut self,
        v: u32,
        direction: Direction,
        targets: &[u32],
        want: Has,
        mut f: impl FnMut(usize, Value) -> Result<ControlFlow<()>, Error>,
    ) -> Result<(), Error> {
        let g = self.graph;
        let [values, _] = &mut self.values;
        if direction != Direction::In {
            search_one(&g.out, (&mut self.out, values), v, targets, want, &mut f)?;
        }
        if direction != Direction::Out {
            let inn = g.inn.as_ref().zip(self.inn.as_mut());
            let (inn, reader) = inn.ok_or(Error::Invalid(NO_IN_LISTS))?;
            search_one(inn, (reader, values), v, targets, want, &mut f)?;
        }
        Ok(())
    }
}

/// [`Reader::gather`] on one adjacency.
fn one<S: Source>(
    side: &Side<'_, S>,
    (reader, values): (&mut S::Reader, &mut Values),
    v: u32,
    k: usize,
    want: Has,
    mut f: impl FnMut(u32, Value) -> Result<(), Error>,
) -> Result<bool, Error> {
    let mut values = ListValues::new(side, values, v, want, VALUES);
    let (list, more) = head(side.lists, reader, v, k)?;
    for (i, &u) in list.iter().enumerate() {
        f(u, values.at(i)?)?;
    }
    Ok(more)
}

/// The first `k` entries of the list of `v`, all of them if it has fewer, and whether
/// it has more.
fn head<'r, S: Source>(
    lists: &'r S,
    reader: &'r mut S::Reader,
    v: u32,
    k: usize,
) -> Result<(&'r [u32], bool), Error> {
    let degree = usize_of(lists.degree(v));
    let to = k.min(degree);
    let list = if to == 0 {
        &[]
    } else {
        lists.list_part(reader, v, (0, 0), to)?
    };
    Ok((list, degree > k))
}

/// [`Reader::walk`] on one adjacency.
fn walk_one<S: Source, B>(
    lists: &S,
    reader: &mut S::Reader,
    v: u32,
    first: usize,
    mut f: impl FnMut(u32) -> Result<ControlFlow<B>, Error>,
) -> Result<Option<B>, Error> {
    let mut parts = Parts::new(lists, v, first);
    loop {
        let part = parts.next(lists, reader)?;
        if part.is_empty() {
            return Ok(None);
        }
        for &u in part {
            if let ControlFlow::Break(x) = f(u)? {
                return Ok(Some(x));
            }
        }
    }
}

/// The entries of the first part of a list that is searched: a smaller part costs about the
/// same.
const FIRST_PART: usize = 128;

/// [`Reader::search`] on one adjacency.
fn search_one<S: Source>(
    side: &Side<'_, S>,
    (reader, values): (&mut S::Reader, &mut Values),
    v: u32,
    mut targets: &[u32],
    want: Has,
    f: &mut impl FnMut(usize, Value) -> Result<ControlFlow<()>, Error>,
) -> Result<(), Error> {
    let mut parts = Parts::new(side.lists, v, FIRST_PART);
    let mut values = ListValues::new(side, values, v, want, 1);
    let (mut entry, mut before) = (0, 0);
    while !targets.is_empty() {
        let part = parts.next(side.lists, reader)?;
        if part.is_empty() {
            break;
        }
        let mut done = false;
        let passed = common(part, targets, |i, j| {
            let flow = f(before + j, values.at(entry + i)?)?;
            done = flow.is_break();
            Ok::<_, Error>(flow)
        })?;
        if done {
            break;
        }
        targets = &targets[passed..];
        before += passed;
        entry += part.len();
    }
    Ok(())
}

/// Calls `f(i, j)` for each `list[i] == targets[j]`, in order, until it breaks. Both rise,
/// each value once. Returns the targets that are at or below the last of `list`. Each step
/// passes over what is smaller by [`gallop`], so that the cost is that of the shorter one
/// times a search in the longer.
fn common<E>(
    list: &[u32],
    targets: &[u32],
    mut f: impl FnMut(usize, usize) -> Result<ControlFlow<()>, E>,
) -> Result<usize, E> {
    let (mut i, mut j) = (0, 0);
    while let Some(&t) = targets.get(j) {
        i = gallop(i, list.len(), |i| list[i] < t);
        match list.get(i) {
            None => break,
            Some(&u) if u == t => {
                if f(i, j)?.is_break() {
                    break;
                }
                (i, j) = (i + 1, j + 1);
            }
            Some(&u) => j = gallop(j, targets.len(), |j| targets[j] < u),
        }
    }
    Ok(j)
}

/// The first of `from..len` that is not `less`, or `len`; `less` holds up to one place and not
/// after it. It looks 1, 2, 4, … places on, then between the last two: twice the logarithm of
/// the way that it goes.
fn gallop(from: usize, len: usize, less: impl Fn(usize) -> bool) -> usize {
    let (mut low, mut step) = (from, 1);
    while low < len && less((low + step - 1).min(len - 1)) {
        low = (low + step).min(len);
        step = step.saturating_mul(2);
    }
    let mut high = (low + step - 1).min(len);
    while low < high {
        let middle = low + (high - low) / 2;
        if less(middle) {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low
}

/// The list of one node, read in parts by `Source::list_part`: the first `first`
/// entries (rounded up to a multiple of four), then each part as long as all before
/// it. A decoding source decodes each entry once.
struct Parts {
    v: u32,
    first: usize,
    degree: usize,
    /// The first entry not read.
    at: usize,
    /// Entry `at − 1`.
    prev: u32,
}

impl Parts {
    fn new<S: Source>(lists: &S, v: u32, first: usize) -> Self {
        let degree = usize_of(lists.degree(v));
        let first = first.clamp(1, degree.max(1)).checked_next_multiple_of(4);
        Self {
            v,
            first: first.unwrap_or(usize::MAX),
            degree,
            at: 0,
            prev: 0,
        }
    }

    /// The next part; empty after the last.
    fn next<'r, S: Source>(
        &mut self,
        lists: &'r S,
        reader: &'r mut S::Reader,
    ) -> Result<&'r [u32], Error> {
        if self.at == self.degree {
            return Ok(&[]);
        }
        let to = match self.at {
            0 => self.first,
            at => at.saturating_mul(2),
        };
        let to = to.min(self.degree);
        let part = lists.list_part(reader, self.v, (self.at, self.prev), to)?;
        self.at = to;
        self.prev = part.last().copied().unwrap_or(self.prev);
        Ok(part)
    }
}

/// The union of the out-list and the in-list of `v`, both sorted: each node once, with
/// its position in each list. A kept loop is taken from the out-list only.
pub(crate) struct Union<'l> {
    out: &'l [u32],
    inn: &'l [u32],
    v: u32,
    i: usize,
    j: usize,
}

impl<'l> Union<'l> {
    pub(crate) fn new(out: &'l [u32], inn: &'l [u32], v: u32) -> Self {
        Self {
            out,
            inn,
            v,
            i: 0,
            j: 0,
        }
    }

    /// Whether every node of both lists has been given.
    pub(crate) fn done(&self) -> bool {
        self.i == self.out.len() && self.j == self.inn.len()
    }
}

impl Iterator for Union<'_> {
    type Item = (u32, Option<usize>, Option<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        let (a, b) = (self.out.get(self.i).copied(), self.inn.get(self.j).copied());
        let u = a.into_iter().chain(b).min()?;
        let i = (a == Some(u)).then_some(self.i);
        let j = (b == Some(u)).then_some(self.j);
        self.i += usize::from(i.is_some());
        self.j += usize::from(j.is_some());
        let j = j.filter(|_| u != self.v || i.is_none());
        Some((u, i, j))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::convert::Infallible;

    use super::*;

    /// A search finds the first place that is not less, wherever it starts, in about twice the
    /// logarithm of the way: a few nodes are looked up in a list of a million at the cost of the
    /// few.
    #[test]
    fn a_search_costs_the_logarithm_of_its_way() {
        for len in [0, 1, 2, 3, 7, 8, 9, 100] {
            for from in 0..=len {
                for to in from..=len {
                    let looks = Cell::new(0_u32);
                    let less = |i: usize| {
                        assert!((from..len).contains(&i), "{i} of {from}..{len}");
                        looks.set(looks.get() + 1);
                        i < to
                    };
                    assert_eq!(gallop(from, len, less), to, "{from}..{len}");
                    assert!(looks.get() <= 2 * (to - from + 1).ilog2() + 2);
                }
            }
        }
    }

    /// The common values of two lists are found with their places, and the targets that a part
    /// passed are not looked up again in the next one.
    #[test]
    fn common_values_are_found_part_by_part() {
        let list: Vec<u32> = (0..1000).map(|i| 3 * i).collect();
        let targets = [0, 1, 3, 4, 299, 300, 301, 2996, 2997, 3000];
        for part in [1, 7, 100, 1000] {
            let (mut found, mut passed) = (Vec::new(), 0);
            for (k, part_of) in list.chunks(part).enumerate() {
                let next = common(part_of, &targets[passed..], |i, j| {
                    found.push((k * part + i, passed + j));
                    Ok::<_, Infallible>(ControlFlow::Continue(()))
                });
                passed += next.unwrap();
            }
            assert_eq!(found, [(0, 0), (1, 2), (100, 5), (999, 8)], "{part}");
        }
    }
}
