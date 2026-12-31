// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layout of a map tree (`docs/spec/eg-layout.md`).
//!
//! - Geometry: on every graph of the oracle's corpus and on graphs of extreme trees, each
//!   disc is in its parent's, no two siblings and no two nodes of a leaf overlap, and the
//!   areas of siblings are as their nodes: checked here, by a reader in Python written
//!   from the specification (`tests/geometry.py`), and by `layout::check`. Those two also
//!   find each rule when it is broken.
//! - Places: linked siblings are nearer than the others, on graphs whose shape is known, and
//!   no region has a better turn toward its links than its own.
//! - The bits of version 2 on graphs of extreme trees, pinned.
//! - Determinism: the same file at 1, 2, 8 and 16 threads, at three budgets, and from sources
//!   in memory and read in windows.
//! - Memory: the plan bounds the ledger's peak; one byte below the least it names nothing
//!   runs, and at it the layout does. Each stage holds what the plan says of it.
//! - A tree that breaks its rules is refused, and lists of one direction give the layout of
//!   both.
//! - A write that fails, or a run that stops, leaves the file without a layout, and the
//!   next run gives the same bytes.

use std::alloc::Global;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use everygraph_community::hierarchy::{HierarchyError, PairWeight};
use everygraph_community::map::measure::{self, Counted::Pairs};
use everygraph_community::map::{self, MapOptions, StoredMap};
use everygraph_community::{EdgeWeights, Options, leiden};
use everygraph_core::{
    Budget, ByteSink, ByteSource, InsufficientBudget, Memory, MemoryAccountant, MemoryError,
    MemoryKind, MemorySource, Pages, ReadError, Rounding, par,
};
use everygraph_fixtures::counted::Counted;
use everygraph_fixtures::file;
use everygraph_format::adjacency::AdjacencyIndex;
use everygraph_format::columns::{self, ColumnSpec, ColumnType, SectionNames, write_column};
use everygraph_format::container::{Container, Input, ResultKey, SECTION_INPUT, Writer};
use everygraph_format::verify::{Depth, Report, verify};
use everygraph_io::faults::{FaultPlan, Faulty};
use everygraph_kernels::edge_map::{Compressed, Error, Settings, Source};
use everygraph_map::layout::{self, Disc, Layout, Plan, StoredLayout};
use everygraph_oracle::corpus::{Tier, entries};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::tier::tier;

use crate::graphs::{Plain, about, nested, ring};

const WINDOW: usize = 1 << 12;

/// A graph file with its map tree.
pub struct Mapped {
    name: String,
    lists: Plain,
    /// Whether the lists may hold a pair in one of its nodes alone.
    directed: bool,
    bytes: Vec<u8>,
    tree: ResultKey,
}

impl Mapped {
    pub fn new(name: &str, lists: Plain, partition: Option<Vec<u32>>, o: &MapOptions) -> Self {
        let mut w = file::undirected(&lists.offsets, &lists.targets);
        let tree = map::key(w.graph_identity().unwrap(), o).unwrap();
        let (memory, settings) = (Memory::unlimited(), Settings::default());
        let partition = partition.unwrap_or_else(|| {
            let found = leiden(&lists.csr(), &memory, settings, &Options::default()).unwrap();
            found.membership.iter().copied().collect()
        });
        let t = map::build(&lists.csr(), &memory, settings, &partition, o).unwrap();
        map::store(&mut w, &tree, &about(), &lists.csr(), &memory, settings, &t).unwrap();
        Self::counted(name, lists, w, tree)
    }

    /// The same with the tree of `partition` whose pairs have the weight that `weight` gives them,
    /// as the number of their edges or as a column of them.
    fn weighted(
        (name, lists): (&str, Plain),
        partition: &[u32],
        o: &MapOptions,
        by: PairWeight<'_>,
        weight: impl Fn(u32, u32) -> f64,
    ) -> Self {
        let mut w = file::undirected(&lists.offsets, &lists.targets);
        let tree = map::weighted_key(w.graph_identity().unwrap(), o, by).unwrap();
        let (memory, settings) = (Memory::unlimited(), Settings::default());
        let of = |v| lists.list(v).iter().map(move |&w| (v.min(w), v.max(w)));
        let weights: Vec<f64> = (0..lists.nodes())
            .flat_map(of)
            .map(|(v, w)| weight(v, w))
            .collect();
        let csr = lists.csr();
        let graph = (&csr, EdgeWeights::Pairs(&weights));
        let mut about = about();
        if let PairWeight::Column(name) = by {
            let spec = ColumnSpec::new(name, ColumnType::Float64, weights.len() as u64);
            let values = columns::Values::F64(&weights);
            write_column(&mut w, "adjacency.out.pair", &spec, values, None).unwrap();
            w.commit().unwrap();
            let file = Container::open(MemorySource::new(w.sink().as_slice().unwrap())).unwrap();
            let section = SectionNames::new("adjacency.out.pair", name).column;
            let held = file.get(&section).unwrap();
            about.inputs.push(Input {
                name: section,
                bytes: held.len,
                modified: None,
                algorithm: SECTION_INPUT.to_owned(),
                digest: held.hash.to_vec(),
            });
        }
        let t = map::build_weighted(graph, &memory, settings, partition, o).unwrap();
        map::store_weighted(&mut w, &tree, &about, graph, &memory, settings, &t).unwrap();
        Self::counted(name, lists, w, tree)
    }

    /// The file of `w`, and in it the pairs of each region of its tree.
    fn counted(
        name: &str,
        lists: Plain,
        mut w: Writer<MemorySource<Vec<u8>>>,
        tree: ResultKey,
    ) -> Self {
        let (memory, settings) = (Memory::unlimited(), Settings::default());
        w.commit().unwrap();
        let held = MemorySource::new(w.sink().as_slice().unwrap().to_vec());
        let file = Container::open(&held).unwrap();
        let stored = StoredMap::find(&file, &tree).unwrap().unwrap();
        let pairs = measure::measure(&file, &stored, &Pairs, &memory, settings).unwrap();
        let key = measure::key(tree.graph(), &tree, &Pairs).unwrap();
        measure::store(&mut w, &key, &about(), &pairs).unwrap();
        w.commit().unwrap();
        Self {
            name: name.to_owned(),
            bytes: w.into_sink().into_inner(),
            lists,
            directed: false,
            tree,
        }
    }

    /// The same graph and tree.
    fn again(&self) -> Self {
        let Plain { offsets, targets } = &self.lists;
        Self {
            name: self.name.clone(),
            lists: Plain {
                offsets: offsets.clone(),
                targets: targets.clone(),
            },
            directed: self.directed,
            bytes: self.bytes.clone(),
            tree: self.tree.clone(),
        }
    }

    /// The file as a source that is never in memory, and its graph's index.
    fn streamed(&self) -> (Counted<MemorySource<&[u8]>>, AdjacencyIndex) {
        let bytes = Counted::new(MemorySource::new(&self.bytes[..]));
        let file = Container::open(&bytes).unwrap();
        let index = file.section("adjacency.out.index").unwrap();
        let mut held = vec![0; index.len() as usize];
        index.read_at(0, &mut held).unwrap();
        (bytes, AdjacencyIndex::parse(&held).unwrap())
    }

    /// What a reader of the graph's lists in windows holds at most.
    fn reader(&self, index: &AdjacencyIndex) -> u64 {
        let n = self.lists.nodes();
        let longest = (0..n).map(|v| self.lists.list(v).len() as u32).max();
        let batch = Settings::default().batch_entries;
        Compressed::reader_bytes(
            n,
            index.entries(),
            index.data_bytes(),
            longest.unwrap(),
            WINDOW,
            batch,
        )
    }

    fn key(&self) -> ResultKey {
        layout::key(self.tree.graph(), &self.tree).unwrap()
    }

    /// Lays the tree out within `memory` on `workers` threads, and stores the layout in
    /// a copy of the file.
    pub fn laid(&self, memory: &Memory, workers: usize) -> (Vec<u8>, Plan) {
        let mut w = Writer::update(MemorySource::new(self.bytes.clone())).unwrap();
        let plan = work(self, &mut w, memory, workers).unwrap();
        w.commit().unwrap();
        (w.into_sink().into_inner(), plan)
    }
}

/// Lays `m` out from its bytes in memory, and adds the layout to `w`.
fn work<K: ByteSink + Send>(
    m: &Mapped,
    w: &mut Writer<K>,
    memory: &Memory,
    workers: usize,
) -> Result<Plan, HierarchyError> {
    par::with_threads(NonZeroUsize::new(workers).unwrap(), || {
        let held = MemorySource::new(&m.bytes[..]);
        let file = Container::open(&held).unwrap();
        let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
        let (plan, made) = laid_out(&tree, (&m.lists.csr(), m.directed), memory, 0, workers)?;
        layout::store(w, &m.key(), &about(), &tree, &made)?;
        Ok(plan)
    })
    .unwrap()
}

fn laid_out<S: ByteSource + Sync, G: Source>(
    tree: &StoredMap<'_, S>,
    (source, directed): (&G, bool),
    memory: &Memory,
    reader: u64,
    workers: usize,
) -> Result<(Plan, Layout), HierarchyError> {
    let plan = Plan::new(tree, memory, workers, reader, WINDOW)?;
    let settings = Settings::default();
    let made = layout::build(tree, source, directed, memory, settings, &plan)?;
    Ok((plan, made))
}

/// Trees of small bounds, so that small graphs have deep ones.
fn small() -> MapOptions {
    MapOptions {
        fan_out: 2..=8,
        leaf: 16,
        ..MapOptions::default()
    }
}

/// The lists of a graph whose tree has several levels.
fn nested_lists() -> Plain {
    let (n, pairs) = nested(&[30, 6, 12], &[5, 2, 1, 0], 1);
    Plain::from_pairs(n, &pairs)
}

/// Communities of several levels, and small ones beside them that are one leaf, each node of
/// which has links to nodes deep in the others.
fn leaves_beside_deep_ones() -> Mapped {
    let (n, mut pairs) = nested(&[30, 6, 12], &[5, 2, 1, 0], 3);
    let mut communities: Vec<u32> = (0..n).map(|v| v / 180).collect();
    for v in 0..60 {
        let near = (v % 10 + 1..10).map(|i| v / 10 * 10 + i);
        pairs.extend(near.map(|w| (n + v, n + w)));
        pairs.extend((0..3).map(|i| (n + v, (v * 97 + i * 13) % n)));
        communities.push(12 + v / 10);
    }
    let lists = Plain::from_pairs(n + 60, &pairs);
    Mapped::new(
        "leaves beside deep ones",
        lists,
        Some(communities),
        &small(),
    )
}

/// A path of 300 nodes in one leaf, which has its pairs as a list, and 20 leaves of one node, each
/// linked to three nodes of it.
fn ones_beside_a_path() -> Mapped {
    let path = (1..300).map(|v| (v - 1, v));
    let ones = (0..20).flat_map(|v| [31, 97, 211].map(|step| (300 + v, (v * step + 7) % 300)));
    let lists = Plain::from_pairs(320, &path.chain(ones).collect::<Vec<_>>());
    let communities = (0..320_u32).map(|v| v.saturating_sub(299)).collect();
    let o = MapOptions {
        leaf: 1000,
        ..MapOptions::default()
    };
    Mapped::new("ones beside a path", lists, Some(communities), &o)
}

/// A ring of 10 cliques of 7 nodes, node `i` of each linked to node `i` of the next: every node
/// has links out of its leaf, and one of them has the place in the middle.
fn linked_cliques() -> Mapped {
    let pairs = (0..70).flat_map(|v| {
        let own = (v % 7 + 1..7).map(move |i| (v, v / 7 * 7 + i));
        own.chain([(v, (v + 7) % 70)])
    });
    let lists = Plain::from_pairs(70, &pairs.collect::<Vec<_>>());
    let cliques = (0..70).map(|v| v / 7).collect();
    Mapped::new(
        "linked cliques",
        lists,
        Some(cliques),
        &MapOptions::default(),
    )
}

/// Graphs of extreme trees.
fn shapes() -> Vec<Mapped> {
    let small = small();
    let path: Vec<(u32, u32)> = (1..500).map(|v| (v - 1, v)).collect();
    let star: Vec<(u32, u32)> = (1..3000).map(|v| (0, v)).collect();
    let grid = |v: u32| {
        [
            (v % 40 < 39).then_some((v, v + 1)),
            (v < 1560).then_some((v, v + 40)),
        ]
    };
    let grid: Vec<(u32, u32)> = (0..1600).flat_map(grid).flatten().collect();
    // One community of 5,000 nodes beside communities of one: sizes far apart.
    let (n, dense) = nested(&[5000], &[6, 0], 5);
    let uneven = (0..n + 7).map(|v| v.saturating_sub(n - 1)).collect();
    let (nodes, pairs) = nested(&[30, 6, 12], &[5, 2, 1, 0], 1);
    vec![
        Mapped::new("one node", Plain::from_pairs(1, &[]), None, &small),
        Mapped::new("no edge", Plain::from_pairs(50, &[]), None, &small),
        Mapped::new("path", Plain::from_pairs(500, &path), None, &small),
        Mapped::new("star", Plain::from_pairs(3000, &star), None, &small),
        Mapped::new("grid", Plain::from_pairs(1600, &grid), None, &small),
        Mapped::new(
            "uneven",
            Plain::from_pairs(n + 7, &dense),
            Some(uneven),
            &small,
        ),
        Mapped::new("nested", Plain::from_pairs(nodes, &pairs), None, &small),
        Mapped::new(
            "nested, default",
            Plain::from_pairs(nodes, &pairs),
            None,
            &MapOptions::default(),
        ),
        linked_cliques(),
    ]
}

/// [`shapes`], and the graphs of the oracle's corpus: before a merge without
/// the few of more than 50,000 nodes, which take most of the time.
fn graphs() -> Vec<Mapped> {
    let (mut out, small) = (shapes(), small());
    let most = tier().pick(50_000, u32::MAX, u32::MAX);
    for e in entries(Tier::Ci).into_iter().filter(|e| e.graph.n <= most) {
        let p = Projection::new(&e.graph);
        let n = p.undirected.n() as u32;
        let mut pairs = Vec::new();
        for u in 0..n {
            pairs.extend(p.undirected.list(u as usize).iter().map(|&w| (u, w)));
            if p.kept_loops(u as usize) > 0 {
                pairs.push((u, u));
            }
        }
        out.push(Mapped::new(
            &e.graph.name,
            Plain::from_pairs(n, &pairs),
            None,
            &small,
        ));
    }
    out
}

/// A layout and its tree, read back from a file as plain vectors.
pub struct Read {
    pub parent: Vec<u32>,
    sizes: Vec<u32>,
    pub leaf: Vec<u32>,
    pub discs: Vec<Disc>,
    radius: Vec<f32>,
    pub places: Vec<[f32; 2]>,
}

impl Read {
    pub fn of(m: &Mapped, bytes: &[u8]) -> Self {
        let memory = Memory::unlimited();
        let file = Container::open(MemorySource::new(bytes)).unwrap();
        let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
        let laid = StoredLayout::find(&file, &m.key()).unwrap().unwrap();
        assert_eq!(
            (laid.regions(), laid.nodes()),
            (tree.regions(), tree.nodes())
        );
        Self {
            parent: tree.parents(&memory).unwrap().iter().copied().collect(),
            sizes: tree.table(&memory).unwrap().nodes.iter().copied().collect(),
            leaf: tree.membership(&memory).unwrap().iter().copied().collect(),
            discs: laid.discs(&memory).unwrap().iter().copied().collect(),
            radius: laid.radius(&memory).unwrap().iter().copied().collect(),
            places: laid.places(&memory).unwrap().iter().copied().collect(),
        }
    }

    /// The groups of discs that share a parent, each with its share of the nodes.
    fn groups(&self) -> Vec<Vec<(Disc, u32)>> {
        let r = self.parent.len();
        let mut out = vec![Vec::new(); r];
        for x in 1..r {
            out[self.parent[x] as usize].push((self.discs[x], self.sizes[x]));
        }
        for (v, &l) in self.leaf.iter().enumerate() {
            let [x, y] = self.places[v];
            out[l as usize].push(([x, y, self.radius[l as usize]], 1));
        }
        out
    }

    /// Every rule of the geometry, by the distances themselves.
    fn rules(&self, name: &str) {
        assert_eq!(self.discs[0], [0.0, 0.0, 1.0], "{name}");
        for (x, group) in self.groups().iter().enumerate() {
            let none = self.leaf.is_empty();
            assert!(none || !group.is_empty(), "{name}: region {x} is empty");
            let wide = group.iter().map(|(d, n)| (d.map(f64::from), f64::from(*n)));
            let wide: Vec<_> = wide.collect();
            for (i, &([a, b, r], n)) in wide.iter().enumerate() {
                assert!(
                    r > 0.0 && a.hypot(b) + r <= 1.0,
                    "{name}: {i} of {x} is outside"
                );
                for &([c, d, s], m) in &wide[..i] {
                    assert!((a - c).hypot(b - d) >= r + s, "{name}: overlap in {x}");
                    let ratio = r * r * m / (s * s * n);
                    assert!((ratio - 1.0).abs() < 1e-6, "{name}: areas in {x}");
                }
            }
        }
    }
}

/// What the strictest readers find in `bytes`.
fn checked(bytes: &[u8]) -> Report {
    let source = MemorySource::new(bytes);
    let memory = Memory::unlimited();
    let mut report = verify(&source, Depth::Deep, &memory).unwrap();
    layout::check(&Container::open(&source).unwrap(), &memory, &mut report).unwrap();
    report
}

#[test]
fn every_layout_keeps_its_geometry_and_the_deep_check_agrees() {
    let memory = Memory::unlimited();
    let (mut files, mut discs) = (Vec::new(), 0);
    for m in graphs() {
        let (bytes, plan) = m.laid(&memory, 2);
        Read::of(&m, &bytes).rules(&m.name);
        let report = checked(&bytes);
        assert!(report.is_intact(), "{}: {report:?}", m.name);
        assert!(report.unchecked.is_empty(), "{}: {report:?}", m.name);
        // One that turns the regions, and one that reads the leaves.
        assert!(plan.passes <= 2, "{}", m.name);
        let read = Read::of(&m, &bytes);
        discs += read.parent.len() + read.leaf.len();
        files.push(bytes);
    }
    if let Some(checked) = geometry("laid", &files) {
        assert_eq!(checked, Ok(discs));
    }
}

/// What `tests/geometry.py` says of `files`: how many discs it checked, or what it found.
/// `None`, said on standard error, where there is no `python3`.
#[expect(clippy::print_stderr, reason = "a skipped check says so")]
fn geometry(name: &str, files: &[Vec<u8>]) -> Option<Result<usize, String>> {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let paths = files.iter().enumerate().map(|(i, bytes)| {
        let path = dir.join(format!("{i}.eg"));
        std::fs::write(&path, bytes).unwrap();
        path
    });
    let run = Command::new("python3")
        .arg("-I")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/geometry.py"))
        .args(paths)
        .output();
    std::fs::remove_dir_all(&dir).unwrap();
    match run {
        Ok(out) if out.status.success() => {
            let discs = String::from_utf8(out.stdout).unwrap();
            Some(Ok(discs.trim().parse().unwrap()))
        }
        Ok(out) => Some(Err(String::from_utf8(out.stderr).unwrap())),
        Err(e) => {
            eprintln!("no python3 here ({e}): the geometry was not read again");
            None
        }
    }
}

/// The mean distance of the linked pairs of siblings over that of the others.
fn linked_over_others(discs: &[Disc], linked: impl Fn(usize, usize) -> bool) -> f64 {
    let mut sums = [(0.0, 0.0); 2];
    for (i, a) in discs.iter().enumerate() {
        for (j, b) in discs[..i].iter().enumerate() {
            let sum = &mut sums[usize::from(linked(i, j))];
            sum.0 += f64::from(a[0] - b[0]).hypot((a[1] - b[1]).into());
            sum.1 += 1.0;
        }
    }
    (sums[1].0 / sums[1].1) / (sums[0].0 / sums[0].1)
}

/// Where the shape of the graph is known, what is linked is near: the nodes of a ring and
/// of a grid in one leaf, and the 12 regions of a ring of cliques.
#[test]
fn linked_siblings_are_nearer_than_the_others() {
    let whole = MapOptions {
        leaf: 100,
        ..MapOptions::default()
    };
    let memory = Memory::unlimited();
    let ring_of = |n: u32| (0..n).map(|v| (v, (v + 1) % n)).collect::<Vec<_>>();
    let grid = |v: u32| {
        [
            (v % 8 < 7).then_some((v, v + 1)),
            (v < 56).then_some((v, v + 8)),
        ]
    };
    let grid: Vec<_> = (0..64).flat_map(grid).flatten().collect();
    for (name, n, pairs, most) in [("ring", 60, ring_of(60), 0.4), ("grid", 64, grid, 0.45)] {
        let lists = Plain::from_pairs(n, &pairs);
        let one = vec![0; n as usize];
        let m = Mapped::new(name, lists, Some(one), &whole);
        let read = Read::of(&m, &m.laid(&memory, 1).0);
        let leaf = read.leaf[0];
        assert!(read.leaf.iter().all(|&l| l == leaf), "{name}: one leaf");
        let discs: Vec<Disc> = read.places.iter().map(|&[x, y]| [x, y, 0.0]).collect();
        let linked = |i: usize, j: usize| m.lists.list(i as u32).contains(&(j as u32));
        let ratio = linked_over_others(&discs, linked);
        assert!(ratio < most, "{name}: {ratio}");
    }
    let (n, pairs) = ring(12, 5);
    let cliques: Vec<u32> = (0..n).map(|v| v / 5).collect();
    let m = Mapped::new(
        "cliques",
        Plain::from_pairs(n, &pairs),
        Some(cliques),
        &whole,
    );
    let read = Read::of(&m, &m.laid(&memory, 1).0);
    let of = |c: usize| read.discs[read.leaf[5 * c] as usize];
    let discs: Vec<Disc> = (0..12).map(of).collect();
    let ratio = linked_over_others(&discs, |i, j| i - j == 1 || i - j == 11);
    assert!(ratio < 0.5, "cliques: {ratio}");
}

/// Whether three nodes of a leaf have the same neighbours in it, each among its own or not: they
/// are turned by themselves.
fn has_twins(lists: &Plain, nodes: &[u32], leaf: &[u32]) -> bool {
    [false, true].into_iter().any(|own| {
        let mut count = BTreeMap::new();
        for &v in nodes {
            let inside = |&&w: &&u32| w != v && leaf[w as usize] == leaf[v as usize];
            let mut near: Vec<u32> = lists.list(v).iter().filter(inside).copied().collect();
            near.extend(own.then_some(v));
            near.sort_unstable();
            *count.entry(near).or_insert(0) += 1;
        }
        count.into_values().any(|n| n > 2)
    })
}

/// No other turn of a region, nor of its mirror, has a larger sum over its links of (the place of
/// the member · the direction of the link): for the children of a region over the links to its
/// siblings, and for the nodes of a leaf over all that leave it. Read from the stored discs.
#[test]
fn no_region_has_a_better_turn_than_its_own() {
    let direction = |[a, b]: [f64; 2], [c, d]: [f64; 2]| {
        let len = (c - a).hypot(d - b);
        [(c - a) / len, (d - b) / len]
    };
    let (mut regions, mut leaves, mut uneven) = (0, 0, 0);
    for m in shapes().into_iter().chain([leaves_beside_deep_ones()]) {
        let read = Read::of(&m, &m.laid(&Memory::unlimited(), 1).0);
        let r = read.parent.len();
        let disc = |x: usize| read.discs[x].map(f64::from);
        let at = |x: usize| [disc(x)[0], disc(x)[1]];
        // The discs on the map.
        let mut map = vec![[0.0, 0.0, 1.0]; r];
        for x in 1..r {
            let ([a, b, c], [x_in, y_in, r_in]) = (map[read.parent[x] as usize], disc(x));
            map[x] = [a + c * x_in, b + c * y_in, c * r_in];
        }
        let mut members = vec![Vec::new(); r];
        let mut nodes = vec![Vec::new(); r];
        for (v, &l) in (0..).zip(&read.leaf) {
            nodes[l as usize].push(v);
            for &w in m.lists.list(v) {
                let (mut a, mut b) = (l as usize, read.leaf[w as usize] as usize);
                if a == b {
                    continue;
                }
                let centre = |x: usize| [map[x][0], map[x][1]];
                let place = read.places[v as usize].map(f64::from);
                members[a].push((place, direction(centre(a), centre(b))));
                let (mut child, mut deeper) = (None, false);
                while read.parent[a] != read.parent[b] {
                    if a > b {
                        (child, a) = (Some(a), read.parent[a] as usize);
                    } else {
                        (deeper, b) = (true, read.parent[b] as usize);
                    }
                }
                uneven += usize::from(child.is_none() && deeper);
                if let Some(child) = child {
                    members[a].push((at(child), direction(at(a), at(b))));
                }
            }
        }
        for (x, members) in members.iter().enumerate().filter(|(_, of)| !of.is_empty()) {
            if has_twins(&m.lists, &nodes[x], &read.leaf) {
                continue;
            }
            let sum = |cos: f64, sin: f64, side: f64| -> f64 {
                let turned = members.iter().map(|&([x, y], [a, b])| {
                    let y = side * y;
                    (cos * x - sin * y) * a + (sin * x + cos * y) * b
                });
                turned.sum()
            };
            let own = sum(1.0, 0.0, 1.0);
            for step in 0..72 {
                let (sin, cos) = (f64::from(step) * 5.0).to_radians().sin_cos();
                for side in [1.0, -1.0] {
                    let other = sum(cos, sin, side);
                    let most = own + 1e-5 * members.len() as f64;
                    assert!(
                        other <= most,
                        "{}: region {x} has {own}, and {other} at {step}, {side}",
                        m.name
                    );
                }
            }
            *(if nodes[x].is_empty() {
                &mut regions
            } else {
                &mut leaves
            }) += 1;
        }
    }
    assert!(
        regions > 50 && leaves > 100 && uneven > 50,
        "{regions}, {leaves}, {uneven}"
    );
}

/// The least budget of a layout of `tree`.
fn least<S: ByteSource + Sync>(tree: &StoredMap<'_, S>, workers: usize, reader: u64) -> u64 {
    let nothing = Memory::from(Arc::new(Budget::new(0)));
    match Plan::new(tree, &nothing, workers, reader, WINDOW) {
        Err(HierarchyError::Graph(Error::Memory(MemoryError::Budget(InsufficientBudget {
            purpose: "layout",
            needed,
            ..
        })))) => needed,
        other => panic!("a refusal that names the least: {other:?}"),
    }
}

#[test]
fn the_same_bytes_at_any_thread_count_budget_and_source_within_the_plan() {
    let (n, pairs) = nested(&[30, 20, 20], &[5, 2, 1, 0], 7);
    let nested = |o| Mapped::new("nested", Plain::from_pairs(n, &pairs), None, o);
    // Half of the nodes are one leaf, more than the least share of a batch.
    let star = (1..n).map(|v| (n, n + v));
    let half: Vec<_> = pairs.iter().copied().chain(star).collect();
    let half = Plain::from_pairs(2 * n, &half);
    let (small, default) = (small(), MapOptions::default());
    for m in [
        nested(&small),
        nested(&default),
        Mapped::new("a star beside", half, None, &default),
    ] {
        let wide = Arc::new(Budget::unlimited());
        let (first, plan) = m.laid(&Memory::from(Arc::clone(&wide)), 1);
        assert_eq!(plan.passes, 2);
        assert!(wide.peak() <= plan.peak(), "{} > {plan:?}", wide.peak());
        assert!(checked(&first).is_intact());

        let (bytes, index) = m.streamed();
        let file = Container::open(&bytes).unwrap();
        let data = file.section("adjacency.out.data").unwrap();
        let lists = Compressed::streamed(&index, &data, WINDOW).unwrap();
        let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
        let reader = m.reader(&index);
        for workers in [1, 2, 8, 16] {
            let least = least(&tree, workers, reader);
            let refused = Memory::from(Arc::new(Budget::new(least - 1)));
            let refused = laid_out(&tree, (&lists, false), &refused, reader, workers);
            assert!(refused.is_err(), "{workers}");
            for budget in [least, least + 20_000, u64::MAX] {
                let ledger = Arc::new(Budget::new(budget));
                let before = lists.bytes_read();
                let (plan, made) = par::with_threads(NonZeroUsize::new(workers).unwrap(), || {
                    laid_out(
                        &tree,
                        (&lists, false),
                        &Memory::from(Arc::clone(&ledger)),
                        reader,
                        workers,
                    )
                })
                .unwrap()
                .unwrap();
                let what = format!("{workers} workers, {budget} bytes, {plan:?}");
                assert!(ledger.peak() <= plan.peak(), "{}: {what}", ledger.peak());
                assert!(plan.peak() <= budget, "{what}");
                assert!(plan.passes > 2 || budget != least, "{what}");
                let read = lists.bytes_read() - before;
                // A task reads whole windows: some bytes at its ends are read twice.
                let most = u64::from(plan.passes) * index.data_bytes() * 3 / 2;
                assert!(read > 0 && read <= most, "{read} bytes: {what}");
                let mut w = Writer::update(MemorySource::new(m.bytes.clone())).unwrap();
                layout::store(&mut w, &m.key(), &about(), &tree, &made).unwrap();
                w.commit().unwrap();
                assert!(w.into_sink().into_inner() == first, "{what}");
            }
        }
    }
}

/// The bits of the layouts of version 2, on the trees that Leiden gives these graphs. The
/// version is in the key, so a layout stored under it must be the one that this build would
/// make of its tree. A change of the layout's code that changes these hashes is a new
/// [`layout::VERSION`]. A change of the trees, with the code as it was, is new values alone.
#[test]
fn the_bits_of_a_version_do_not_change() {
    let hash = |m: &Mapped| {
        let (bytes, _) = m.laid(&Memory::unlimited(), 1);
        let fold = |h: u64, w: u32| (h ^ u64::from(w)).wrapping_mul(0x0100_0000_01B3);
        parts(m, &bytes)
            .into_iter()
            .fold(0xCBF2_9CE4_8422_2325, fold)
    };
    let found: Vec<(String, u64)> = shapes().iter().map(|m| (m.name.clone(), hash(m))).collect();
    let expected = [
        ("one node", 0x8AD6_A120_87EE_EF8D),
        ("no edge", 0x2D77_5E65_792B_F7A3),
        ("path", 0x7297_521E_CA86_A1F0),
        ("star", 0xD35C_90B9_0846_3F7E),
        ("grid", 0x918A_7003_82F8_6F59),
        ("uneven", 0xE63C_9933_90A6_C956),
        ("nested", 0x06C2_F494_4307_5252),
        ("nested, default", 0x9CCF_9413_ECC7_11F9),
        ("linked cliques", 0x14A5_D81A_3A50_8ADC),
    ];
    let expected: Vec<(String, u64)> = expected.map(|(n, h)| (n.to_owned(), h)).to_vec();
    assert_eq!((layout::VERSION, found), (2, expected));
}

/// `m`'s file with a layout whose values `change` changed after they were made.
fn forged(m: &Mapped, change: impl FnOnce(&mut Read, &mut [u64; 2])) -> Vec<u8> {
    let mut read = Read::of(m, &m.laid(&Memory::unlimited(), 1).0);
    let mut head = [read.discs.len() as u64, read.places.len() as u64];
    change(&mut read, &mut head);
    let held = MemorySource::new(&m.bytes[..]);
    let file = Container::open(&held).unwrap();
    let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
    let mut about = about();
    about.inputs = tree.inputs(&["parent"]);
    let mut w = Writer::update(MemorySource::new(m.bytes.clone())).unwrap();
    let key = m.key();
    w.add_result(&key, &about, &head).unwrap();
    w.add_result_part(&key, "discs", read.discs.iter().flatten().copied())
        .unwrap();
    w.add_result_part(&key, "radius", read.radius.iter().copied())
        .unwrap();
    w.add_result_part(&key, "places", read.places.iter().flatten().copied())
        .unwrap();
    w.commit().unwrap();
    w.into_sink().into_inner()
}

#[test]
fn the_deep_check_finds_every_broken_rule() {
    let m = Mapped::new("nested", nested_lists(), None, &small());
    assert!(checked(&forged(&m, |_, _| ())).is_intact());
    // The first two children of the root, and two nodes of one leaf.
    let near = |r: &mut Read| {
        let [a, b] = [r.discs[1], r.discs[2]];
        let apart = (a[0] - b[0]).hypot(a[1] - b[1]);
        // Two times the gap nearer: the least overlap that rounding does not hide.
        let by = (apart - a[2] - b[2]) * 1.01 / apart;
        r.discs[2][0] += (a[0] - b[0]) * by;
        r.discs[2][1] += (a[1] - b[1]) * by;
    };
    let mate = |r: &Read, v: usize| {
        (0..r.leaf.len())
            .find(|&w| w != v && r.leaf[w] == r.leaf[v])
            .unwrap()
    };
    type Change<'a> = Box<dyn FnOnce(&mut Read, &mut [u64; 2]) + 'a>;
    let cases: Vec<(&str, Change<'_>)> = vec![
        (
            "children of region 0: two discs that overlap",
            Box::new(|r, _| near(r)),
        ),
        (
            "children of region 0: a disc that is not in its parent's",
            Box::new(|r, _| r.discs[1][0] = 1.0),
        ),
        (
            "children of region 0: a disc that is not in its parent's",
            Box::new(|r, _| r.discs[1][1] = f32::NAN),
        ),
        (
            "children of region 0: a radius that is not in (0, 1]",
            Box::new(|r, _| r.discs[1][2] = 0.0),
        ),
        (
            "children of region 0: areas that are not as the nodes",
            Box::new(|r, _| r.discs[1][2] *= 0.999),
        ),
        (
            "the root is not the unit disc",
            Box::new(|r, _| r.discs[0][2] = 0.5),
        ),
        (
            "two discs that overlap",
            Box::new(|r, _| r.places[0] = r.places[mate(r, 0)]),
        ),
        (
            "a disc that is not in its parent's",
            Box::new(|r, _| r.places[0] = [0.0, -1.0]),
        ),
        (
            "nodes of leaf 0: a radius without nodes",
            Box::new(|r, _| r.radius[0] = 0.5),
        ),
        (
            "the part radius is of another length",
            Box::new(|r, _| r.radius.truncate(3)),
        ),
        (
            "not of the regions and nodes of its map tree",
            Box::new(|r, head| {
                r.places.pop();
                head[1] -= 1;
            }),
        ),
        (
            "too many regions or nodes",
            Box::new(|_, head| head[0] = u64::MAX),
        ),
    ];
    for (i, (what, change)) in cases.into_iter().enumerate() {
        let bytes = forged(&m, change);
        // The rules of the geometry, by the reader in Python too.
        if i < 8
            && let Some(read) = geometry(&format!("forged-{i}"), std::slice::from_ref(&bytes))
        {
            assert!(read.is_err(), "{what}");
        }
        let report = checked(&bytes);
        let found = format!("{:?}", report.problems);
        assert!(
            !report.is_intact() && found.contains(what),
            "{what}: {report:?}"
        );
    }
}

/// `m`'s file with a part changed by `change`, 4 or 8 bytes a value: `part` of its map tree, or
/// `pairs/part` of the measure of its pairs. Neither is stale by it.
fn damaged<const N: usize>(m: &Mapped, part: &str, change: impl FnOnce(&mut [[u8; N]])) -> Vec<u8> {
    let held = MemorySource::new(&m.bytes[..]);
    let file = Container::open(&held).unwrap();
    let mut w = Writer::update(MemorySource::new(m.bytes.clone())).unwrap();
    let read = |name: &str| {
        let section = file.section(name).unwrap();
        let mut bytes = vec![0; section.len() as usize];
        section.read_at(0, &mut bytes).unwrap();
        bytes
    };
    let mut change = Some(change);
    let pairs = measure::key(m.tree.graph(), &m.tree, &Pairs).unwrap();
    for (key, whose) in [(&m.tree, ""), (&pairs, "pairs/")] {
        let name = key.section_name().unwrap();
        let head: Vec<u64> = (read(&name)[16..].as_chunks().0.iter())
            .map(|&b| u64::from_le_bytes(b))
            .collect();
        w.add_result(key, &about(), &head).unwrap();
        let prefix = format!("{name}/");
        let parts = file.entries().iter();
        for e in parts.filter(|e| e.name.starts_with(&prefix)) {
            let mut bytes = read(&e.name);
            let of = &e.name[prefix.len()..];
            if part.strip_prefix(whose) == Some(of) {
                change.take().unwrap()(bytes[16..].as_chunks_mut().0);
            }
            let mut section = w.begin_result_part(key, of, e.kind).unwrap();
            section.write(&bytes).unwrap();
            section.finish().unwrap();
        }
    }
    assert!(change.is_none(), "no part {part}");
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// A tree that breaks its rules is refused where it would give a number that is not finite, a
/// place in another region, or pairs past the room of their leaf.
#[test]
fn a_damaged_tree_is_refused() {
    let m = Mapped::new("nested", nested_lists(), None, &small());
    let read = Read::of(&m, &m.laid(&Memory::unlimited(), 1).0);
    let parents = &read.parent;
    let inner = parents[parents.len() - 1] as usize;
    let first = |p: u32| parents.iter().skip(1).position(|&q| q == p).unwrap() + 1;
    let refused = |bytes: Vec<u8>, what: &str| {
        let m = Mapped { bytes, ..m.again() };
        let mut w = Writer::update(MemorySource::new(m.bytes.clone())).unwrap();
        let refused = work(&m, &mut w, &Memory::unlimited(), 1).unwrap_err();
        assert!(refused.to_string().contains(what), "{what}: {refused}");
    };
    for x in [1, inner, parents.len() - 1] {
        let bytes = damaged(&m, "nodes", |nodes| nodes[x] = 0_u32.to_le_bytes());
        refused(bytes, "a region without nodes");
    }
    let none = 0_u64.to_le_bytes();
    let bytes = damaged(&m, "volume", |volume| volume[1] = none);
    refused(bytes, "an internal weight above half its volume");
    let bytes = damaged(&m, "internal", |internal| internal[1] = none);
    let hollow = Mapped { bytes, ..m.again() };
    let bytes = damaged(&hollow, "volume", |volume| volume[1] = none);
    refused(bytes, "a pair of a region whose volume is 0");
    // The first child of region 2 becomes the last of region 1.
    let moved = first(2);
    let bytes = damaged(&m, "parent", |parent| parent[moved] = 1_u32.to_le_bytes());
    refused(bytes, "a pair of the sibling graph that are no siblings");
    let last = parents.len() - 1;
    let uneven = "leaves do not hold its nodes";
    for nodes in [1, 8192, 1 << 16, u32::MAX] {
        let bytes = damaged(&m, "nodes", |of| of[last] = nodes.to_le_bytes());
        refused(bytes, uneven);
    }
    // More nodes in all than 32 bits count.
    let bytes = damaged(&m, "nodes", |of| of.fill(u32::MAX.to_le_bytes()));
    refused(bytes, uneven);
    // The same, with the right number of nodes after the count begins again at 0.
    let leaves: Vec<usize> = (1..parents.len())
        .filter(|&x| parents.iter().skip(1).all(|&p| p as usize != x))
        .collect();
    let bytes = damaged(&m, "nodes", |of| {
        let mut left = read.leaf.len() as u32;
        for (i, &x) in leaves.iter().enumerate().rev() {
            let nodes = match i {
                0 | 1 => u32::MAX,
                2 => left,
                _ => 1,
            };
            left -= u32::from(i > 2);
            of[x] = nodes.to_le_bytes();
        }
    });
    refused(bytes, uneven);
    // A node in a region that is no leaf.
    let bytes = damaged(&m, "membership", |of| of[0] = 0_u32.to_le_bytes());
    refused(bytes, uneven);
    // A node in another leaf than the counts say.
    let other = read.leaf.iter().find(|&&l| l != read.leaf[0]).unwrap();
    let bytes = damaged(&m, "membership", |of| of[0] = other.to_le_bytes());
    refused(bytes, "holds more nodes than it says");
    let bytes = damaged(&m, "pairs/internal", |of| {
        of[last] = 1_u64.to_le_bytes();
    });
    refused(bytes, "has more pairs than it says");
}

/// Children that need more room than one allocation has are refused before anything is held.
#[test]
fn a_region_of_too_many_children_is_refused() {
    let plan = |children: u32| {
        let o = MapOptions {
            fan_out: 2..=children,
            ..MapOptions::default()
        };
        let pairs: Vec<_> = (0..children).map(|v| (2 * v, 2 * v + 1)).collect();
        let lists = Plain::from_pairs(2 * children, &pairs);
        let apart = (0..2 * children).map(|v| v / 2).collect();
        let m = Mapped::new("apart", lists, Some(apart), &o);
        let file = Container::open(MemorySource::new(&m.bytes[..])).unwrap();
        let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
        Plan::new(&tree, &Memory::unlimited(), 1, 0, WINDOW)
    };
    assert!(plan(8_190).is_ok());
    let refused = plan(8_191).unwrap_err().to_string();
    assert!(refused.contains("layout room"), "{refused}");
}

/// The weights of a tree say nothing of how many pairs a leaf has. Where each pair has the same
/// one the layout is that of the tree without weights, and where they are far apart, so that the
/// weight inside a leaf is less or more than its pairs, it keeps every rule within its plan.
#[test]
fn a_tree_with_weights_has_the_room_of_its_pairs() {
    let (column, small) = (PairWeight::Column("amount"), small());
    for m in [
        linked_cliques(),
        ones_beside_a_path(),
        leaves_beside_deep_ones(),
    ] {
        let whose = Read::of(&m, &m.laid(&Memory::unlimited(), 1).0).leaf;
        let plain = Mapped::new(&m.name, m.again().lists, Some(whose.clone()), &small);
        let plain = parts(&plain, &plain.laid(&Memory::unlimited(), 1).0);
        let leaf = |v: u32| whose[v as usize];
        let heavy = |inside: f64, across: f64| {
            move |v: u32, w: u32| if leaf(v) == leaf(w) { inside } else { across }
        };
        let half = |_, _| 0.5;
        // Pairs that the rows of the data repeat: 4 times each, or some of them.
        let four = |_, _| 4.0;
        let some = |v: u32, w: u32| f64::from(1 + (v * 7 + w) % 9 / 8 * 1000);
        let (light, heavy) = (heavy(1.0 / 1024.0, 1024.0), heavy(1024.0, 1.0 / 1024.0));
        type Weight<'a> = &'a dyn Fn(u32, u32) -> f64;
        let weights: [(&str, PairWeight<'_>, Weight<'_>, bool); 5] = [
            ("the same column", column, &half, true),
            ("as many edges", PairWeight::Edges, &four, true),
            ("some repeated", PairWeight::Edges, &some, false),
            ("light leaves", column, &light, false),
            ("heavy leaves", column, &heavy, false),
        ];
        for (what, by, weight, same) in weights {
            let what = format!("{}, {what}", m.name);
            let lists = m.again().lists;
            let weighted = Mapped::weighted((&what, lists), &whose, &small, by, weight);
            let ledger = Arc::new(Budget::unlimited());
            let (bytes, plan) = weighted.laid(&Memory::from(Arc::clone(&ledger)), 1);
            assert!(ledger.peak() <= plan.peak(), "{what}: {plan:?}");
            Read::of(&weighted, &bytes).rules(&what);
            assert!(checked(&bytes).is_intact(), "{what}");
            assert!(!same || parts(&weighted, &bytes) == plain, "{what}");
        }
    }
}

/// A layout is planned from the pairs that the tree's measure counts: without it there is none.
#[test]
fn a_tree_whose_pairs_are_not_counted_is_refused() {
    let mut m = linked_cliques();
    let mut w = Writer::update(MemorySource::new(m.bytes)).unwrap();
    let pairs = measure::key(m.tree.graph(), &m.tree, &Pairs).unwrap();
    w.remove(&pairs.section_name().unwrap()).unwrap();
    w.commit().unwrap();
    m.bytes = w.into_sink().into_inner();
    let mut w = Writer::update(MemorySource::new(m.bytes.clone())).unwrap();
    let refused = work(&m, &mut w, &Memory::unlimited(), 1).unwrap_err();
    assert!(refused.to_string().contains("not counted yet"), "{refused}");
}

/// A measure of the pairs that is not one of this tree is refused by name: one of another number of
/// regions, one with fewer values than it says, and two whose values are not counts: one that says so.
#[test]
fn a_measure_that_is_not_of_the_tree_is_refused() {
    let m = linked_cliques();
    let key = measure::key(m.tree.graph(), &m.tree, &Pairs).unwrap();
    let file = Container::open(MemorySource::new(&m.bytes[..])).unwrap();
    let root = file.find_result(&key).unwrap().unwrap();
    let mut head = [0_u64; 5];
    root.read(0, &mut head).unwrap();
    let regions = head[0];
    let with = |regions: u64, values: u64, float: bool, code: u64| {
        let mut w = Writer::update(MemorySource::new(m.bytes.clone())).unwrap();
        let [_, siblings, directed, _, scale] = head;
        let head = [regions, siblings, directed, code, scale];
        w.add_result(&key, &about(), &head).unwrap();
        let part = "internal";
        match float {
            true => w.add_result_part(&key, part, (0..values).map(|_| 0.0_f64)),
            false => w.add_result_part(&key, part, 0..values),
        }
        .unwrap();
        w.commit().unwrap();
        let bytes = w.into_sink().into_inner();
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
        Plan::new(&tree, &Memory::unlimited(), 1, 0, WINDOW).map(drop)
    };
    let (count, sum) = (head[3], 3);
    with(regions, regions, false, count).unwrap();
    for (what, regions, values, float, code) in [
        ("cannot be", regions + 1, regions + 1, false, count),
        ("cannot be", regions - 1, regions - 1, false, count),
        ("cannot be", regions, regions - 1, false, count),
        ("cannot be", regions, regions, false, sum),
        ("values of another type", regions, regions, true, count),
    ] {
        let refused = with(regions, values, float, code).unwrap_err().to_string();
        assert!(refused.contains(what), "{regions}, {values}: {refused}");
    }
}

/// Each read of the counts that fails, of those that a plan makes, is its error: no leaf has the
/// room of none.
#[test]
fn a_plan_whose_pairs_cannot_be_read_is_an_error() {
    /// Bytes of which one read that starts in a range fails, after so many that do not.
    struct Failing<'a>(MemorySource<&'a [u8]>, std::ops::Range<u64>, AtomicU64);
    impl ByteSource for Failing<'_> {
        fn len(&self) -> u64 {
            self.0.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
            let counts = self.1.contains(&offset) && !buf.is_empty();
            let fails = counts && self.2.fetch_sub(1, Relaxed) == 0;
            self.0.read_at(if fails { self.len() } else { offset }, buf)
        }
    }
    let m = linked_cliques();
    let key = measure::key(m.tree.graph(), &m.tree, &Pairs).unwrap();
    let name = format!("{}/internal", key.section_name().unwrap());
    let file = Container::open(MemorySource::new(&m.bytes[..])).unwrap();
    let part = file.get(&name).unwrap();
    let mut before = 0;
    loop {
        let range = part.offset..part.offset + part.len;
        let source = Failing(MemorySource::new(&m.bytes[..]), range, before.into());
        let file = Container::open(source).unwrap();
        let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
        let plan = Plan::new(&tree, &Memory::unlimited(), 1, 0, WINDOW);
        let failed = file.source().2.load(Relaxed) > before;
        assert_eq!(plan.is_err(), failed, "after {before} reads: {plan:?}");
        if !failed {
            break;
        }
        before += 1;
    }
    assert!(before > 2, "{before} reads");
}

/// The room of a leaf is that of its nodes and of the words of its pairs, no pair more: a star, one
/// leaf at any size, has its pairs as a list, and a clique as a bit for each two nodes.
#[test]
fn a_leaf_has_the_room_of_its_pairs_to_the_byte() {
    let star: Vec<(u32, u32)> = (1..101).map(|v| (0, v)).collect();
    let clique: Vec<_> = (0..64)
        .flat_map(|v| (v + 1..64).map(move |w| (v, w)))
        .collect();
    // The number of pairs, then two nodes each; or 64 rows of 64 bits. And 40 bytes a node.
    for (name, nodes, pairs, bytes) in [
        ("star", 101, star, 8 * (1 + 2 * 100) + 40 * 101),
        ("clique", 64, clique, 8 * 64 + 40 * 64),
    ] {
        let lists = Plain::from_pairs(nodes, &pairs);
        let one = vec![0; nodes as usize];
        let m = Mapped::new(name, lists, Some(one), &MapOptions::default());
        let plan = m.laid(&Memory::unlimited(), 1).1;
        assert_eq!(
            (plan.pairs, plan.stages[2].least_batch),
            (bytes, bytes),
            "{name}"
        );
    }
}

/// The direction of a pair is ignored, and a loop is no pair: lists that hold each pair in
/// one direction, and lists with a loop at every node, give the same layout.
#[test]
fn the_lists_of_one_direction_and_loops_give_the_same_layout() {
    type Keep = fn(u32, u32) -> bool;
    let up: Keep = |v, w| v < w;
    let down: Keep = |v, w| v > w;
    let mixed: Keep = |v, w| (v < w) == ((v + w) % 3 == 0);
    for m in [
        Mapped::new("nested", nested_lists(), None, &small()),
        leaves_beside_deep_ones(),
        ones_beside_a_path(),
    ] {
        let (whole, _) = m.laid(&Memory::unlimited(), 1);
        for (name, keep, loops) in [
            ("up", up, false),
            ("down", down, false),
            ("mixed", mixed, false),
            ("loops", |_, _| true, true),
        ] {
            let mut lists = Plain {
                offsets: vec![0],
                targets: Vec::new(),
            };
            for v in 0..m.lists.nodes() {
                let list = m.lists.list(v).iter().copied();
                lists.targets.extend(list.filter(|&w| keep(v, w)));
                if loops {
                    lists.targets.push(v);
                }
                let from = lists.offsets[v as usize] as usize;
                lists.targets[from..].sort_unstable();
                lists.offsets.push(lists.targets.len() as u64);
            }
            let other = Mapped {
                lists,
                directed: !loops,
                ..m.again()
            };
            let (bytes, _) = other.laid(&Memory::unlimited(), 1);
            assert!(bytes == whole, "{}: {name}", m.name);
        }
    }
}

/// An unlimited ledger that keeps the peak of each stage of a layout: the second starts with
/// the leaves, the third with the centres of the regions.
struct Stages {
    pages: Pages,
    /// The stage, what is held, and the peaks.
    held: Mutex<(usize, u64, [u64; 3])>,
}

impl MemoryAccountant for Stages {
    fn try_reserve(
        &self,
        purpose: &'static str,
        _: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let (stage, held, peaks) = &mut *self.held.lock().unwrap();
        *stage = match purpose {
            "layout leaves" => (*stage).max(1),
            "layout centres" => 2,
            _ => *stage,
        };
        *held += bytes;
        peaks[*stage] = peaks[*stage].max(*held);
        Ok(())
    }

    fn release(&self, _: &'static str, _: MemoryKind, bytes: u64) {
        self.held.lock().unwrap().1 -= bytes;
    }

    fn available(&self) -> u64 {
        u64::MAX
    }

    fn pages(&self) -> Pages {
        self.pages
    }
}

/// Each stage holds what the plan says: a plan that is one array short fails here, or one array
/// of a page backend. One that counts more than 4 bytes a region and a byte a node too many
/// fails too, or an array too many. The first tree has many regions, the second few.
#[test]
fn each_stage_holds_what_the_plan_says() {
    static GLOBAL: Global = Global;
    // Larger than all that is held: the peak in pages is the number of arrays.
    const PAGE: u64 = 1 << 40;
    let pages = Pages::new("pages", &GLOBAL).with_rounding(|| Rounding {
        from: 1,
        page: PAGE,
    });
    // The entries that a reader of the sibling graph decodes at once, as in the plan.
    const BATCH: usize = 4096;
    let (n, pairs) = nested(&[30, 20, 20], &[5, 2, 1, 0], 7);
    let thirty = (0..n).map(|v| v / 400).collect();
    for (leaf, partition) in [(1, None), (400, Some(thirty))] {
        let o = MapOptions { leaf, ..small() };
        let m = Mapped::new("nested", Plain::from_pairs(n, &pairs), partition, &o);
        // The tree is read, not lent, so its parts are held too.
        let (bytes, _) = m.streamed();
        let file = Container::open(&bytes).unwrap();
        let tree = StoredMap::find(&file, &m.tree).unwrap().unwrap();
        let regions = u64::from(tree.regions());
        let held = |pages: Pages, work: &(dyn Fn(&Memory) + Sync)| {
            let ledger = Arc::new(Stages {
                pages,
                held: Mutex::default(),
            });
            par::with_threads(NonZeroUsize::MIN, || work(&Memory::new(ledger.clone()))).unwrap();
            ledger.held.lock().unwrap().2
        };
        let siblings = |memory: &Memory| {
            let scanned = tree.read_siblings(memory, WINDOW, |lists, _| {
                let mut reader = lists.reader(memory, BATCH, 64)?;
                for from in (0..tree.regions()).step_by(64) {
                    let some = from..tree.regions().min(from + 64);
                    lists.scan(&mut reader, some, |_| true, |_, _, _| ())?;
                }
                Ok(())
            });
            scanned.unwrap();
        };
        let (most, reader) = tree.sibling_bytes(8, WINDOW, BATCH).unwrap();
        // What the sibling graph takes less than its own bound.
        let unused = most + reader - held(Pages::HEAP, &siblings)[0];
        for (pages, paged) in [(Pages::HEAP, false), (pages, true)] {
            let plan = Mutex::new(None);
            let peaks = held(pages, &|memory| {
                let made = laid_out(&tree, (&m.lists.csr(), false), memory, 0, 1).unwrap();
                *plan.lock().unwrap() = Some(made.0);
            });
            let plan = plan.into_inner().unwrap().unwrap();
            let [first, second, third] = plan.stages.map(|s| s.state + s.workers);
            let planned = [first, second, third + plan.pairs];
            let what = format!("{regions} regions, {n} nodes: {peaks:?} of {planned:?}");
            let within = peaks.iter().zip(planned).all(|(&peak, plan)| peak <= plan);
            assert!(within, "{what}");
            let mut spare = [0, 1, 2].map(|i| planned[i] - peaks[i]);
            spare[0] -= unused;
            if paged {
                let [arrays, planned] = [peaks, planned].map(|of| of.map(|bytes| bytes / PAGE));
                assert_eq!(arrays, planned, "{what}");
            } else {
                assert!(
                    spare.iter().all(|&s| s < 4 * regions + u64::from(n)),
                    "{what}, {spare:?}"
                );
            }
        }
    }
}

/// A layout that the check cannot check is said to be unchecked, and is no problem.
#[test]
fn a_stale_layout_and_too_little_memory_are_unchecked() {
    let m = Mapped::new("nested", nested_lists(), None, &small());
    let (bytes, _) = m.laid(&Memory::unlimited(), 1);
    // A changed volume leaves the tree as it is for the geometry.
    let laid = Mapped { bytes, ..m.again() };
    let changed = damaged(&laid, "volume", |of| of[1] = u64::MAX.to_le_bytes());
    let unchecked = |bytes: &[u8], memory: &Memory| {
        let mut report = Report::default();
        let file = Container::open(MemorySource::new(bytes)).unwrap();
        layout::check(&file, memory, &mut report).unwrap();
        assert!(report.problems.is_empty(), "{report:?}");
        report.unchecked.join("\n")
    };
    let free = Arc::new(Budget::unlimited());
    let within = |limit| Memory::from(Arc::new(Budget::new(limit)));
    assert_eq!(unchecked(&laid.bytes, &Memory::from(free.clone())), "");
    assert_eq!(unchecked(&laid.bytes, &within(2 * free.peak())), "");
    for limit in [0, free.peak() / 2] {
        let found = unchecked(&laid.bytes, &within(limit));
        assert!(found.ends_with(": not enough memory"), "{limit}: {found}");
    }
    let found = unchecked(&changed, &Memory::unlimited());
    assert!(
        found.contains(": stale, ") && found.ends_with("/volume changed"),
        "{found}"
    );
}

/// A run stopped at each step of its writes, as a killed process leaves the file, and a
/// device that fails there.
#[test]
fn a_stopped_run_leaves_no_layout_and_the_next_gives_the_same_bytes() {
    let (n, pairs) = nested(&[40, 5], &[5, 1, 0], 9);
    let m = Mapped::new("nested", Plain::from_pairs(n, &pairs), None, &small());
    let memory = Memory::unlimited();
    let (whole, _) = m.laid(&memory, 1);
    let run = |sink: &mut Faulty<MemorySource<Vec<u8>>>| -> Result<(), String> {
        let mut w = Writer::update(sink).map_err(|e| e.to_string())?;
        work(&m, &mut w, &memory, 1).map_err(|e| e.to_string())?;
        w.commit().map(drop).map_err(|e| e.to_string())
    };
    let start = || MemorySource::new(m.bytes.clone());
    let mut counter = Faulty::new(start(), FaultPlan::NONE);
    run(&mut counter).unwrap();
    assert!(counter.ops() > 0);
    let mut stopped = 0;
    for k in 0..counter.ops() {
        let mut sink = Faulty::new(start(), FaultPlan::at(k));
        let outcome = run(&mut sink);
        for bytes in [sink.durable().to_vec(), sink.into_inner().into_inner()] {
            // A commit cut short is noted, and what it was made on is whole.
            assert_eq!(checked(&bytes).problems, [], "step {k}");
            let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let found = StoredLayout::find(&file, &m.key()).unwrap().is_some();
            assert!(found || outcome.is_err(), "step {k}");
            if !found {
                stopped += 1;
                let (bytes, _) = Mapped { bytes, ..m.again() }.laid(&memory, 1);
                assert_eq!(parts(&m, &bytes), parts(&m, &whole), "step {k}");
            }
        }
    }
    assert!(stopped > 0);
}

/// The bits of a stored layout.
fn parts(m: &Mapped, bytes: &[u8]) -> Vec<u32> {
    let read = Read::of(m, bytes);
    let discs = read.discs.iter().flatten();
    let nodes = read.radius.iter().chain(read.places.iter().flatten());
    discs.chain(nodes).map(|x| x.to_bits()).collect()
}
