// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the tests of the crate share: a graph given by its pairs (the model the
//! answers are checked against), stored in every source the edge-map framework reads,
//! and a run of one query on all of them, which must agree.

#![allow(dead_code, reason = "each test uses part of it")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code: small graphs, files for the mapped and streamed sources"
)]

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{AccessHint, ByteSource, Memory, ReadError};
use everygraph_io::FileSource;
use everygraph_kernels::edge_map::{Compressed, Error, Raw, Source};
use everygraph_kernels::operation::{EntryValues, PairValues};
use everygraph_query::QueryGraph;

/// What a pair carries: its events, the sum of their weights, the first and last time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Agg {
    pub edges: u64,
    pub weight: f64,
    pub first: i64,
    pub last: i64,
}

impl Agg {
    fn add(&mut self, w: f64, t: i64) {
        self.edges += 1;
        self.weight += w;
        self.first = self.first.min(t);
        self.last = self.last.max(t);
    }

    /// The two directions of a pair, as `Both` reports them.
    pub fn and(self, o: Self) -> Self {
        Self {
            edges: self.edges + o.edges,
            weight: self.weight + o.weight,
            first: self.first.min(o.first),
            last: self.last.max(o.last),
        }
    }
}

/// A graph given by its pairs, as its lists store them: on an undirected graph both
/// `(u, v)` and `(v, u)`, a loop once.
#[derive(Clone, Debug)]
pub struct Model {
    pub n: u32,
    pub directed: bool,
    pub out: BTreeMap<(u32, u32), Agg>,
    pub inn: BTreeMap<(u32, u32), Agg>,
}

impl Model {
    /// The graph of `rows` (`source`, `target`, weight, time): every row an event, every
    /// loop kept.
    pub fn new(n: u32, directed: bool, rows: &[(u32, u32, f64, i64)]) -> Self {
        let empty = |t| Agg {
            edges: 0,
            weight: 0.0,
            first: t,
            last: t,
        };
        let mut out = BTreeMap::new();
        for &(s, d, w, t) in rows {
            out.entry((s, d)).or_insert_with(|| empty(t)).add(w, t);
            if !directed && s != d {
                out.entry((d, s)).or_insert_with(|| empty(t)).add(w, t);
            }
        }
        let inn = out.iter().map(|(&(s, d), &a)| ((d, s), a)).collect();
        Self {
            n,
            directed,
            out,
            inn,
        }
    }

    /// The out-list (`inn` false) or the in-list of `v`.
    pub fn list(&self, v: u32, inn: bool) -> Vec<(u32, Agg)> {
        let map = if inn && self.directed {
            &self.inn
        } else {
            &self.out
        };
        map.range((v, 0)..=(v, u32::MAX))
            .map(|(&(_, u), &a)| (u, a))
            .collect()
    }

    /// The neighbours of `v` in the undirected projection, a loop once: out and in
    /// merged, each pair the sum of both directions.
    pub fn both(&self, v: u32) -> Vec<(u32, Agg)> {
        let mut all: BTreeMap<u32, Agg> = self.list(v, false).into_iter().collect();
        if self.directed {
            for (u, a) in self.list(v, true) {
                if u == v {
                    continue;
                }
                all.entry(u).and_modify(|x| *x = x.and(a)).or_insert(a);
            }
        }
        all.into_iter().collect()
    }

    fn lists(&self, inn: bool) -> Lists {
        let mut l = Lists::default();
        l.offsets.push(0);
        for v in 0..self.n {
            for (u, a) in self.list(v, inn) {
                l.targets.push(u);
                l.edges.0.push(a.edges);
                l.weight.0.push(a.weight);
                l.times.0.push([a.first, a.last]);
            }
            l.offsets.push(l.targets.len() as u64);
        }
        l
    }
}

/// One adjacency as a raw CSR with its per-entry columns.
#[derive(Clone, Debug, Default)]
pub struct Lists {
    pub offsets: Vec<u64>,
    pub targets: Vec<u32>,
    pub edges: Column<u64>,
    pub weight: Column<f64>,
    pub times: Column<[i64; 2]>,
}

/// A value for each entry, in memory.
#[derive(Clone, Debug)]
pub struct Column<T>(pub Vec<T>);

impl<T> Default for Column<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Copy + Debug + Send + Sync> EntryValues<T> for Column<T> {
    fn read(&self, first: u64, out: &mut [T]) -> Result<(), Error> {
        let first = first as usize;
        out.copy_from_slice(&self.0[first..first + out.len()]);
        Ok(())
    }
}

/// A byte source that counts what is read from it.
pub struct Counted<S> {
    pub inner: S,
    pub reads: AtomicU64,
}

impl<S: ByteSource> ByteSource for Counted<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.reads.fetch_add(buf.len() as u64, Ordering::Relaxed);
        self.inner.read_at(offset, buf)
    }

    fn advise(&self, range: std::ops::Range<u64>, hint: AccessHint) {
        self.inner.advise(range, hint);
    }
}

/// One adjacency in every storage the sources read, with its lists, its decoded form and
/// a file that counts what is read from it.
pub struct Stored {
    pub lists: Lists,
    pub raw: Raw<'static>,
    pub file: Counted<FileSource>,
    stored: everygraph_fixtures::Stored,
}

impl Stored {
    pub fn new(lists: Lists) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("query");
        let stored = everygraph_fixtures::Stored::new(&lists.offsets, &lists.targets, &dir);
        Self {
            raw: Raw::decode(&stored.adjacency(), &Memory::unlimited()).unwrap(),
            file: Counted {
                inner: FileSource::open(stored.path()).unwrap(),
                reads: AtomicU64::new(0),
            },
            lists,
            stored,
        }
    }

    pub fn pairs(&self) -> PairValues<'_> {
        PairValues {
            edges: Some(&self.lists.edges),
            weight: Some(&self.lists.weight),
            times: Some(&self.lists.times),
        }
    }

    pub fn csr(&self) -> Raw<'_> {
        Raw::new(&self.lists.offsets, &self.lists.targets).unwrap()
    }

    pub fn heap(&self) -> Compressed<'_> {
        Compressed::new(self.stored.adjacency())
    }

    pub fn mapped(&self) -> Compressed<'_> {
        Compressed::mapped(self.stored.index(), self.stored.map()).unwrap()
    }

    /// The compressed lists read through the file in the smallest window.
    pub fn streamed(&self) -> Compressed<'_> {
        Compressed::streamed(self.stored.index(), &self.file, 0).unwrap()
    }
}

/// A model stored in every source: its out-lists and, if directed, its in-lists.
pub struct Fixture {
    pub model: Model,
    pub out: Stored,
    pub inn: Option<Stored>,
}

impl Fixture {
    pub fn new(model: Model) -> Self {
        let inn = model.directed.then(|| Stored::new(model.lists(true)));
        Self {
            out: Stored::new(model.lists(false)),
            inn,
            model,
        }
    }

    /// The query graph over `out` and `inn`, with every column.
    pub fn graph<'a, S: Source>(&'a self, out: &'a S, inn: Option<&'a S>) -> QueryGraph<'a, S> {
        let inn = inn.zip(self.inn.as_ref().map(Stored::pairs));
        QueryGraph::new((out, self.out.pairs()), inn, self.model.directed).unwrap()
    }
}

/// A query, run on any source.
pub trait Query {
    type Out: PartialEq + Debug;
    fn run<S: Source>(&self, g: &QueryGraph<'_, S>) -> Self::Out;
}

/// `q` on every source of `f`; every answer must be the first one, which is returned.
pub fn on_every_source<Q: Query>(f: &Fixture, q: &Q) -> Q::Out {
    let inn = f.inn.as_ref();
    let answers = [
        (
            "csr",
            q.run(&f.graph(&f.out.csr(), inn.map(Stored::csr).as_ref())),
        ),
        ("raw copy", q.run(&f.graph(&f.out.raw, inn.map(|s| &s.raw)))),
        (
            "heap",
            q.run(&f.graph(&f.out.heap(), inn.map(Stored::heap).as_ref())),
        ),
        (
            "mapped",
            q.run(&f.graph(&f.out.mapped(), inn.map(Stored::mapped).as_ref())),
        ),
        (
            "streamed",
            q.run(&f.graph(&f.out.streamed(), inn.map(Stored::streamed).as_ref())),
        ),
    ];
    let mut answers = answers.into_iter();
    let (_, first) = answers.next().unwrap();
    for (name, a) in answers {
        assert_eq!(a, first, "{name} differs from csr");
    }
    first
}
