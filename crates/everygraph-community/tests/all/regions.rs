// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the regions of a stored map tree hold: measures and summaries.
//!
//! - Oracle: on every graph of the oracle's corpus, directed or not, with its repeated
//!   pairs and loops under its semantics and a weight column of every kind of type,
//!   `tests/recount.py` counts every amount and every summary again from the rows.
//! - A small graph counted by hand, a tree made by hand, floats over the whole range of
//!   exponents, columns that have no sum.
//! - Stored: the strictest readers find the results intact and `check` recomputes them; a
//!   seeded wrong value is found; the bytes are the same at 1, 4 and 16 threads and at two
//!   budgets; a budget one byte below the declared memory is refused, naming it.

#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::print_stderr
)]

use std::alloc::Global;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use everygraph_community::hierarchy::{self, HierarchyError};
use everygraph_community::map::measure::{self, Counted, Measure};
use everygraph_community::map::summary::{self, By, Kept, Summary};
use everygraph_community::map::{self, AmountType, MapOptions, StoredMap};
use everygraph_core::{
    Budget, ByteSource, ExactSum, InsufficientBudget, Memory, MemoryAccountant, MemoryError,
    MemoryKind, MemorySource, NodeArray, Pages, Rounding, par,
};
use everygraph_fixtures::encoded;
use everygraph_format::adjacency::{Adjacency, Batch, encode_events};
use everygraph_format::columns::{
    Bits, CodeWidth, ColumnSpec, ColumnType, ColumnWriter, Dictionary, SectionNames, TimeUnit,
    Values, write_column,
};
use everygraph_format::container::{Container, Kind as Section, Provenance, ResultKey, Writer};
use everygraph_format::identity;
use everygraph_format::verify::{Depth, Problem, verify};
use everygraph_io::faults::{FaultPlan, Faulty};
use everygraph_kernels::edge_map::{Compressed, Error, Settings, block_nodes};
use everygraph_oracle::corpus::{PYTHON_MAX_NODES, Tier, specs};
use everygraph_oracle::generators::generate;
use everygraph_oracle::graph::{Duplicates, Graph, SelfLoops, Semantics};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::tier::tier;
use serde_json::{Value, json};

use crate::map::{Parts, forged, reheaded, tree};
use crate::support::{Plain as Lists, about, checked, nested};

/// A graph file being written.
pub type File = Writer<MemorySource<Vec<u8>>>;

/// The values of a weight column, one a row of the input.
#[derive(Clone)]
pub enum Weights {
    Float(ColumnType, Vec<f64>),
    Integer(ColumnType, Vec<i128>),
}

const DECIMAL_OF_SUMS: ColumnType = ColumnType::Decimal128 {
    precision: 38,
    scale: 0,
};

impl Weights {
    /// A weight column of the `kind`-th type, of `rows` rows of all sizes and signs.
    fn of(kind: usize, rows: usize) -> Self {
        let small = |i: usize| ((i * 7919) % 2003) as i128 - 700;
        let float = |i: usize| small(i) as f64 / 7.0 * 2_f64.powi((i % 90) as i32 - 45);
        let wide = |scale: i8| ColumnType::Decimal256 {
            precision: 50,
            scale,
        };
        let narrow = |precision, scale| ColumnType::Decimal128 { precision, scale };
        let integers =
            |ty, f: &dyn Fn(usize) -> i128| Self::Integer(ty, (0..rows).map(f).collect());
        match kind % 9 {
            0 => Self::Float(ColumnType::Float64, (0..rows).map(float).collect()),
            1 => Self::Float(
                ColumnType::Float32,
                (0..rows).map(|i| f64::from(float(i) as f32)).collect(),
            ),
            2 => integers(ColumnType::Int32, &|i| small(i) * 1_000_000),
            3 => integers(ColumnType::UInt8, &|i| small(i).rem_euclid(256)),
            4 => integers(ColumnType::UInt64, &|i| {
                i128::from(u64::MAX) - small(i).abs()
            }),
            5 => integers(narrow(26, -2), &small),
            6 => integers(narrow(27, 2), &|i| small(i) * 10_i128.pow(23)),
            7 => integers(wide(3), &|i| small(i) * 10_i128.pow(34)),
            _ => integers(ColumnType::Int64, &|i| {
                i128::from(i64::MIN) + small(i).abs()
            }),
        }
    }

    fn ty(&self) -> ColumnType {
        match self {
            Self::Float(ty, _) | Self::Integer(ty, _) => *ty,
        }
    }

    /// The type of the reported sum of its values (`graph-semantics.md` § 4.3).
    fn summed(&self) -> ColumnType {
        match self.ty() {
            ColumnType::Float32 | ColumnType::Float64 => ColumnType::Float64,
            ColumnType::Decimal128 { precision, scale } if precision <= 26 => {
                ColumnType::Decimal128 {
                    precision: 38,
                    scale,
                }
            }
            ColumnType::Decimal128 { scale, .. } | ColumnType::Decimal256 { scale, .. } => {
                ColumnType::Decimal256 {
                    precision: 76,
                    scale,
                }
            }
            _ => DECIMAL_OF_SUMS,
        }
    }

    /// The sum of the values of `rows`.
    pub fn sum(&self, rows: &[usize]) -> (f64, i128) {
        match self {
            Self::Float(_, v) => {
                let mut sum = ExactSum::new();
                rows.iter().for_each(|&r| sum.add(v[r]));
                (sum.value(), 0)
            }
            Self::Integer(_, v) => (0.0, rows.iter().map(|&r| v[r]).sum()),
        }
    }

    fn json(&self) -> Value {
        let ty = match self.ty() {
            ColumnType::Decimal128 { precision, scale } => {
                format!("decimal128({precision}, {scale})")
            }
            ColumnType::Decimal256 { precision, scale } => {
                format!("decimal256({precision}, {scale})")
            }
            ty => format!("{ty:?}").to_lowercase(),
        };
        let values: Vec<String> = match self {
            Self::Float(_, v) => v.iter().map(|x| format!("{x:?}")).collect(),
            Self::Integer(_, v) => v.iter().map(ToString::to_string).collect(),
        };
        json!({"type": ty, "values": values})
    }
}

/// Writes the column `name` of `scope`, of type `ty`, from values given both ways.
fn add_numbers(w: &mut File, scope: &str, name: &str, ty: ColumnType, values: &[(f64, i128)]) {
    let spec = ColumnSpec::new(name, ty, values.len() as u64);
    macro_rules! integers {
        ($t:ty) => {{
            let v: Vec<$t> = values
                .iter()
                .map(|x| <$t>::try_from(x.1).unwrap())
                .collect();
            write_column(w, scope, &spec, &v[..], None)
        }};
    }
    match ty {
        ColumnType::Float64 => {
            let v: Vec<f64> = values.iter().map(|x| x.0).collect();
            write_column(w, scope, &spec, &v[..], None)
        }
        ColumnType::Float32 => {
            let v: Vec<f32> = values.iter().map(|x| x.0 as f32).collect();
            write_column(w, scope, &spec, &v[..], None)
        }
        ColumnType::Int8 => integers!(i8),
        ColumnType::Int16 => integers!(i16),
        ColumnType::Int32 => integers!(i32),
        ColumnType::Int64 => integers!(i64),
        ColumnType::UInt8 => integers!(u8),
        ColumnType::UInt16 => integers!(u16),
        ColumnType::UInt32 => integers!(u32),
        ColumnType::UInt64 => integers!(u64),
        ColumnType::Decimal128 { .. } => integers!(i128),
        ColumnType::Decimal256 { .. } => {
            let mut v = Vec::new();
            for x in values {
                v.extend(x.1.to_le_bytes());
                v.extend([if x.1 < 0 { 0xff } else { 0 }; 16]);
            }
            write_column(w, scope, &spec, Values::Bytes(&v), None)
        }
        _ => unreachable!("{ty:?}"),
    }
    .unwrap();
}

/// The text and the score of each node; `None` where it has none.
#[derive(Clone)]
struct Nodes {
    text: Vec<Option<&'static str>>,
    score: Vec<Option<f64>>,
}

impl Nodes {
    /// Columns with nulls, ties, zeros of both signs and values that are not numbers. The
    /// smallest text is not the one of the smallest node.
    fn of(n: u32) -> Self {
        let texts = ["nl", "it", "", "de", "éire", "fr", "zz", "be"];
        let scores = [0.0, -0.0, 3.5, f64::NAN, -2.0, f64::INFINITY, 3.5, 1e-300];
        let mix = |v: u32, by: u32| (v.wrapping_mul(2_654_435_761) >> by) as usize;
        Self {
            text: (0..n)
                .map(|v| (mix(v, 9) % 11 > 1).then(|| texts[mix(v, 13) % 64 % 11 % 8]))
                .collect(),
            score: (0..n)
                .map(|v| (mix(v, 7) % 5 > 0).then(|| scores[mix(v, 17) % 8]))
                .collect(),
        }
    }

    /// Writes them as the node columns `country` and `score`, the dictionary holding a text
    /// twice and others in no row.
    fn write(&self, w: &mut File) {
        let mut texts: Vec<&str> = self.text.iter().flatten().copied().collect();
        texts.sort_unstable();
        texts.dedup();
        texts.reverse();
        let twice = texts.first().copied().unwrap_or("x");
        let unused: Vec<String> = (0..300).map(|i| format!("in no row {i}")).collect();
        texts.push(twice);
        let last = texts.len() - 1;
        texts.extend(unused.iter().map(String::as_str));
        let codes: Vec<u16> = (0..)
            .zip(&self.text)
            .map(|(v, t)| {
                let Some(t) = t else { return 0 };
                let first = texts.iter().position(|x| x == t).unwrap();
                (if first == 0 && v % 2 == 1 {
                    last
                } else {
                    first
                }) as u16
            })
            .collect();
        let (offsets, bytes) = Dictionary::parts(&texts);
        let spec = ColumnSpec {
            dictionary: Some(Dictionary {
                offsets: &offsets,
                bytes: &bytes,
            }),
            ..ColumnSpec::new(
                "country",
                ColumnType::Dictionary(CodeWidth::U16),
                codes.len() as u64,
            )
        };
        nullable(w, spec, codes[..].into(), &self.text);
        let scores: Vec<f64> = self.score.iter().map(|s| s.unwrap_or(9.0)).collect();
        let spec = ColumnSpec::new("score", ColumnType::Float64, scores.len() as u64);
        nullable(w, spec, scores[..].into(), &self.score);
    }
}

/// Writes a node column of one batch whose rows with `None` in `valid` are null.
fn nullable<T>(w: &mut File, spec: ColumnSpec<'_>, values: Values<'_>, valid: &[Option<T>]) {
    let spec = ColumnSpec {
        nullable: true,
        batch_rows: spec.rows.max(1).next_power_of_two(),
        ..spec
    };
    let mut bits = vec![0_u8; valid.len().div_ceil(8)];
    for (i, _) in valid.iter().enumerate().filter(|(_, v)| v.is_some()) {
        bits[i / 8] |= 1 << (i % 8);
    }
    let mut column = ColumnWriter::begin(w, "nodes", &spec, None).unwrap();
    if spec.rows > 0 {
        let bits = Bits {
            bytes: &bits,
            offset: 0,
            len: spec.rows,
        };
        column.write_batch(&[values], &[bits]).unwrap();
    }
    column.finish().unwrap();
}

/// The rows of each pair of `g` that a build keeps under its semantics: of an undirected graph,
/// the smaller node first; one row where repeated pairs are dropped.
pub fn rows_of(g: &Graph) -> BTreeMap<(u32, u32), Vec<usize>> {
    let mut pairs: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (row, (&u, &v)) in g.src.iter().zip(&g.dst).enumerate() {
        if u == v && g.semantics.self_loops == SelfLoops::Drop {
            continue;
        }
        let pair = if g.directed {
            (u, v)
        } else {
            (u.min(v), u.max(v))
        };
        let rows = pairs.entry(pair).or_default();
        if rows.is_empty() || g.semantics.duplicates != Duplicates::Collapse {
            rows.push(row);
        }
    }
    pairs
}

/// The file of `g` under its semantics with the weight columns `columns`, as a build writes it.
pub fn written(g: &Graph, columns: &[(&str, &Weights)]) -> File {
    let duplicates = g.semantics.duplicates;
    let mut pairs = rows_of(g);
    let edges = match duplicates {
        Duplicates::Events => pairs.values().map(Vec::len).sum(),
        _ => pairs.len(),
    };
    let mut reversed: BTreeMap<_, _> = pairs
        .iter()
        .map(|(&(u, v), rows)| ((v, u), rows.clone()))
        .collect();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    if g.directed {
        add_lists(&mut w, "adjacency.in", g, &reversed, columns);
    } else {
        pairs.append(&mut reversed);
    }
    add_lists(&mut w, "adjacency.out", g, &pairs, columns);
    let name = |x: Value| x.as_str().unwrap().to_owned();
    let record = Provenance {
        engine: "everygraph test".into(),
        operation: "ingest".into(),
        parameters: [
            ("directed", g.directed.to_string()),
            ("self_loops", name(json!(g.semantics.self_loops))),
            ("duplicates", name(json!(duplicates))),
            ("counts.edges", edges.to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
        ..Provenance::default()
    };
    let memory = Memory::unlimited();
    identity::seal(&mut w, "provenance/ingest", record, g.directed, &memory).unwrap();
    w.commit().unwrap();
    w
}

/// The file of `g` ([`written`]) with the weight column `w` of `weights` and the node columns
/// of `nodes`, and the map tree of its undirected projection.
fn stored(g: &Graph, weights: &Weights, nodes: &Nodes, o: &MapOptions) -> (Vec<u8>, ResultKey) {
    let mut w = written(g, &[("w", weights)]);
    nodes.write(&mut w);
    w.commit().unwrap();
    let memory = Memory::unlimited();

    let p = Projection::new(g);
    let (offsets, targets) = p.lists_with_loops(&p.undirected);
    let lists = Lists { offsets, targets };
    let t = tree(&lists, None, o).1;
    let key = map::key(w.graph_identity().unwrap(), o).unwrap();
    let (csr, settings) = (lists.csr(), Settings::default());
    map::store(&mut w, &key, &about(), &csr, &memory, settings, &t).unwrap();
    w.commit().unwrap();
    (w.into_sink().into_inner(), key)
}

/// Writes the adjacency `scope` of `g` with the lists of `pairs`, the input rows of each
/// pair, and `columns`.
fn add_lists(
    w: &mut File,
    scope: &str,
    g: &Graph,
    pairs: &BTreeMap<(u32, u32), Vec<usize>>,
    columns: &[(&str, &Weights)],
) {
    let mut lists = vec![Vec::new(); g.n as usize];
    for &(u, v) in pairs.keys() {
        lists[u as usize].push(v);
    }
    let multiplicities = || pairs.values().map(|rows| rows.len() as u64);
    let (entries, events) = (pairs.len() as u64, multiplicities().sum::<u64>());
    let repeated = g.semantics.duplicates == Duplicates::Events && events > entries;
    let lists = encoded(lists, repeated);
    let mut section = |name: &str, kind, bytes: &[u8]| {
        w.add_section(&format!("{scope}.{name}"), kind, bytes, None)
            .unwrap();
    };
    section("index", Section::ADJACENCY_INDEX, lists.index.as_bytes());
    section("data", Section::ADJACENCY_DATA, &lists.data);
    if repeated {
        let e = encode_events(entries, events, multiplicities()).unwrap();
        section("events", Section::ADJACENCY_EVENTS, &e);
    }
    let scope = format!("{scope}.pair");
    for (name, weights) in columns {
        let ty = if g.semantics.duplicates == Duplicates::Collapse {
            weights.ty()
        } else {
            weights.summed()
        };
        let sums: Vec<_> = pairs.values().map(|rows| weights.sum(rows)).collect();
        add_numbers(w, &scope, name, ty, &sums);
    }
    if g.semantics.duplicates == Duplicates::Sum {
        let counts: Vec<_> = multiplicities().map(|m| (0.0, i128::from(m))).collect();
        add_numbers(w, &scope, "edges", ColumnType::UInt64, &counts);
    }
}

fn counted() -> [Counted; 3] {
    [Counted::Pairs, Counted::Events, Counted::Sum("w".into())]
}

const K: u32 = 3;

fn kept() -> [Kept<'static>; 2] {
    [(By::Category, "country"), (By::Score, "score")].map(|(by, column)| Kept {
        by,
        scope: "nodes",
        column,
        k: K,
    })
}

/// `bytes`, a graph file with the map tree of `tree`, with every measure and summary of it
/// computed within `memory`, and the keys of these.
fn with_results(bytes: &[u8], tree: &ResultKey, memory: &Memory) -> (Vec<u8>, Vec<ResultKey>) {
    let source = MemorySource::new(bytes);
    let file = Container::open(&source).unwrap();
    let map = StoredMap::find(&file, tree).unwrap().unwrap();
    let graph = file.graph_identity().unwrap();
    let mut w = Writer::update(MemorySource::new(bytes.to_vec())).unwrap();
    let mut keys = Vec::new();
    for c in &counted() {
        let key = measure::key(graph, tree, c).unwrap();
        let m = measure::measure(&file, &map, c, memory, Settings::default()).unwrap();
        measure::store(&mut w, &key, &about(), &m).unwrap();
        keys.push(key);
    }
    for k in &kept() {
        let key = summary::key(graph, tree, k).unwrap();
        let s = summary::summarize(&file, &map, k, memory).unwrap();
        summary::store(&mut w, &key, &about(), &s).unwrap();
        keys.push(key);
    }
    w.commit().unwrap();
    (w.into_sink().into_inner(), keys)
}

/// The words of the type of an amount in the root of a measure.
fn root_of(ty: AmountType) -> [i64; 2] {
    match ty {
        AmountType::Uint64 => [0, 0],
        AmountType::Decimal128 { scale } => [1, scale.into()],
        AmountType::Decimal256 { scale } => [2, scale.into()],
        AmountType::Float64 => [3, 0],
    }
}

/// What `tests/recount.py` reads of one graph: its rows, and what the file holds.
fn case(g: &Graph, weights: &Weights, nodes: &Nodes, tree: &ResultKey, bytes: &[u8]) -> Value {
    let memory = Memory::unlimited();
    let source = MemorySource::new(bytes);
    let file = Container::open(&source).unwrap();
    let map = StoredMap::find(&file, tree).unwrap().unwrap();
    let graph = file.graph_identity().unwrap();
    let measures: Vec<Value> = counted()
        .iter()
        .zip(["pairs", "events", "sum"])
        .map(|(c, name)| {
            let key = measure::key(graph, tree, c).unwrap();
            let m = Measure::find(&file, &key, &memory).unwrap().unwrap();
            let parts: BTreeMap<_, Vec<u64>> = m
                .parts
                .iter()
                .map(|(name, x)| (*name, x.iter().copied().collect()))
                .collect();
            assert_eq!(m.directed, g.directed);
            json!({"counted": name, "amount": root_of(m.amount), "parts": parts})
        })
        .collect();
    let [category, score] = kept().map(|k| {
        let key = summary::key(graph, tree, &k).unwrap();
        let s = Summary::find(&file, &key, &memory).unwrap().unwrap();
        assert_eq!(s.k, K);
        s.parts
            .iter()
            .map(|(name, x)| (*name, x.iter().copied().collect()))
            .collect::<BTreeMap<_, Vec<u32>>>()
    });
    let ids = |v: NodeArray<u32>| v.iter().copied().collect::<Vec<_>>();
    json!({
        "name": g.name,
        "directed": g.directed,
        "keep_loops": g.semantics.self_loops == SelfLoops::Keep,
        "duplicates": g.semantics.duplicates,
        "rows": g.src.iter().zip(&g.dst).collect::<Vec<_>>(),
        "weight": weights.json(),
        "category": nodes.text,
        "score": nodes.score.iter().map(|s| s.map(|x| format!("{x:?}"))).collect::<Vec<_>>(),
        "k": K,
        "parent": ids(map.parents(&memory).unwrap()),
        "leaf": ids(map.membership(&memory).unwrap()),
        "measures": measures,
        "summaries": {"category": category, "score": score},
    })
}

/// Runs `tests/recount.py` on `cases`: how many graphs agree, or the first that does not.
/// `None`, said on standard error, where there is no `python3`.
fn recount(name: &str, cases: &[Value]) -> Option<Result<usize, String>> {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let lines: Vec<String> = cases.iter().map(ToString::to_string).collect();
    std::fs::write(&path, lines.join("\n")).unwrap();
    let run = Command::new("python3")
        .arg("-I")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/recount.py"))
        .arg(&path)
        .output();
    std::fs::remove_file(&path).unwrap();
    match run {
        Ok(out) if out.status.success() => Some(Ok(String::from_utf8(out.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap())),
        Ok(out) => Some(Err(String::from_utf8(out.stderr).unwrap())),
        Err(e) => {
            eprintln!("no python3 here ({e}): nothing was counted again");
            None
        }
    }
}

/// A tree of many levels on small graphs.
fn deep() -> MapOptions {
    MapOptions {
        fan_out: 2..=4,
        leaf: 3,
        ..MapOptions::default()
    }
}

#[test]
#[cfg_attr(miri, ignore = "starts a process")]
fn a_recount_of_the_rows_agrees_on_every_oracle_graph() {
    let tier = tier().pick(Tier::Ci, Tier::Nightly, Tier::Nightly);
    let mut cases = Vec::new();
    for (i, g) in specs(tier).iter().map(generate).enumerate() {
        let g = &g;
        // A graph without nodes has no map tree.
        if g.n == 0 || g.n > PYTHON_MAX_NODES {
            continue;
        }
        let weights = Weights::of(i, g.rows());
        let nodes = Nodes::of(g.n);
        let (bytes, tree) = stored(g, &weights, &nodes, &deep());
        let (bytes, _) = with_results(&bytes, &tree, &Memory::unlimited());
        let report = checked(&bytes);
        assert!(report.is_intact(), "{}: {report:?}", g.name);
        cases.push(case(g, &weights, &nodes, &tree, &bytes));
    }
    let Some(agree) = recount("regions.json", &cases) else {
        return;
    };
    assert_eq!(agree, Ok(cases.len()));
    // The script finds a word that is off by one.
    let mut wrong = cases[cases.len() - 2].clone();
    let word = &mut wrong["measures"][0]["parts"]["internal"][0];
    *word = json!(word.as_u64().unwrap() + 1);
    let found = recount("wrong.json", &[wrong]).unwrap();
    assert!(found.unwrap_err().contains("pairs, internal"));
}

/// The graph of these rows.
pub fn graph(n: u32, directed: bool, semantics: Semantics, rows: &[(u32, u32)]) -> Graph {
    let mut g = Graph::with_nodes("by hand", n, directed);
    (g.src, g.dst) = rows.iter().copied().unzip();
    g.semantics = semantics;
    g
}

pub const KEPT_LOOPS: Semantics = Semantics {
    self_loops: SelfLoops::Keep,
    duplicates: Duplicates::Events,
};

/// `bytes` with a map tree of these `parents` and leaves under `key` instead of its own:
/// one that no builder made.
fn by_hand(bytes: &[u8], key: &ResultKey, parents: &[u32], leaf: &[u32]) -> Vec<u8> {
    let file = Container::open(MemorySource::new(bytes)).unwrap();
    let map = StoredMap::find(&file, key).unwrap().unwrap();
    let r = parents.len();
    let mut p = Parts::of(&map, &file, key);
    p.head[0] = r as u64;
    p.parent = parents.to_vec();
    p.kind = vec![2; r];
    p.kind[0] = 0;
    p.membership = leaf.to_vec();
    p.nodes = vec![1; r];
    (p.internal, p.volume) = (vec![1; r], vec![2; r]);
    let ordered = |a: usize, b: usize| a != b && a > 0 && b > 0 && parents[a] == parents[b];
    p.siblings = (0..r)
        .flat_map(|a| (0..r).map(move |b| (a, b)))
        .filter(|&(a, b)| ordered(a, b))
        .map(|(a, b)| ((a as u32, b as u32), 1))
        .collect();
    p.written(bytes, key)
}

/// The parts of a result, plain.
fn plain<T: Copy>(parts: &[(&'static str, NodeArray<T>)]) -> Vec<(&'static str, Vec<T>)> {
    parts
        .iter()
        .map(|(name, x)| (*name, x.iter().copied().collect()))
        .collect()
}

/// Regions 1 = {0, 1, 2} and 2 = {3, 4, 5} below the root, 3 = {0, 1} and 4 = {2} below 1.
#[test]
fn the_regions_of_a_tree_made_by_hand_hold_what_a_count_by_hand_says() {
    let rows = [(0, 1), (0, 1), (1, 0), (1, 2), (3, 4), (5, 5), (0, 5)];
    let g = graph(6, true, KEPT_LOOPS, &rows);
    let weights = vec![1.5, 2.5, 8.0, 16.0, 32.0, 64.0, 128.0];
    let weights = Weights::Float(ColumnType::Float64, weights);
    let nodes = Nodes {
        text: vec![
            Some("it"),
            Some("de"),
            Some("de"),
            None,
            Some("fr"),
            Some("it"),
        ],
        score: vec![
            Some(1.0),
            None,
            Some(3.0),
            Some(-0.0),
            Some(f64::NAN),
            Some(0.0),
        ],
    };
    let (bytes, tree) = stored(&g, &weights, &nodes, &deep());
    let bytes = by_hand(&bytes, &tree, &[0, 0, 0, 1, 1], &[3, 3, 4, 2, 2, 2]);
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    let memory = Memory::unlimited();
    let measured = |c: &Counted| {
        let m = measure::measure(&file, &map, c, &memory, Settings::default()).unwrap();
        plain(&m.parts)
    };
    let as_float = |(name, x): (&'static str, Vec<u64>)| {
        (name, x.into_iter().map(f64::from_bits).collect::<Vec<_>>())
    };
    assert_eq!(
        measured(&Counted::Events),
        [
            ("internal", vec![7, 4, 2, 3, 0]),
            ("out", vec![0, 1, 0, 2, 0]),
            ("in", vec![0, 0, 1, 0, 1]),
            ("matrix.out", vec![1, 1]),
            ("matrix.in", vec![0, 0]),
        ]
    );
    assert_eq!(
        measured(&Counted::Pairs)[0],
        ("internal", vec![6, 3, 2, 2, 0])
    );
    let sums: Vec<_> = measured(&Counted::Sum("w".into()))
        .into_iter()
        .map(as_float)
        .collect();
    assert_eq!(
        sums,
        [
            ("internal", vec![252.0, 28.0, 96.0, 12.0, 0.0]),
            ("out", vec![0.0, 128.0, 0.0, 144.0, 0.0]),
            ("in", vec![0.0, 0.0, 128.0, 0.0, 16.0]),
            ("matrix.out", vec![128.0, 16.0]),
            ("matrix.in", vec![0.0, 0.0]),
        ]
    );
    let [category, score] = kept().map(|k| {
        let k = Kept { k: 2, ..k };
        plain(&summary::summarize(&file, &map, &k, &memory).unwrap().parts)
    });
    assert_eq!(
        category,
        [
            ("valued", vec![5, 3, 2, 2, 1]),
            ("category", vec![1, 0, 1, 0, 4, 0, 1, 0, 1, 0]),
            ("count", vec![2, 2, 2, 1, 1, 1, 1, 1, 1, 0]),
        ]
    );
    assert_eq!(
        score,
        [
            ("ranked", vec![2, 2, 2, 1, 1]),
            ("node", vec![2, 0, 2, 0, 3, 5, 0, 0, 2, 0]),
        ]
    );
}

/// The sum of `values`, one pair each, over the one region of a graph, as the words of
/// its amount.
fn total(values: &Weights, duplicates: Duplicates) -> Result<Vec<u64>, String> {
    let count = match values {
        Weights::Float(_, v) => v.len(),
        Weights::Integer(_, v) => v.len(),
    } as u32;
    let semantics = Semantics {
        duplicates,
        ..Semantics::default()
    };
    let rows: Vec<_> = (0..count).map(|v| (v, v + 1)).collect();
    let g = graph(count + 1, true, semantics, &rows);
    let (bytes, tree) = stored(&g, values, &Nodes::of(g.n), &MapOptions::default());
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    let c = Counted::Sum("w".into());
    let m = measure::measure(&file, &map, &c, &Memory::unlimited(), Settings::default())
        .map_err(|e| e.to_string())?;
    let words = m.amount.words();
    Ok(m.parts[0].1.iter().copied().take(words).collect())
}

/// A sum in `f64`, in a cell of a fixed width, or that wraps, fails here.
#[test]
fn a_sum_is_exact_up_to_the_end_of_its_type_and_refused_past_it() {
    let float = |v: &[f64]| {
        let v = Weights::Float(ColumnType::Float64, v.to_vec());
        total(&v, Duplicates::Events).map(|w| f64::from_bits(w[0]))
    };
    let least = f64::from_bits(1);
    assert_eq!(float(&[1e300, least, -1e300]), Ok(least));
    assert_eq!(float(&[f64::MAX, f64::MAX, -f64::MAX]), Ok(f64::MAX));
    assert_eq!(
        float(&[1.0, 2_f64.powi(-53), least]),
        Ok(1.0 + f64::EPSILON)
    );
    assert_eq!(float(&[1.0, 2_f64.powi(-53)]), Ok(1.0));
    assert_eq!(float(&[0.0, -0.0]).map(f64::to_bits), Ok(0));
    // Seven values whose sum needs 64 bits of the lowest one's unit, and its sign one more.
    let (most, one) = ((1_i128 << 53) - 1, (1_i128 << 52) + 1);
    let mut full = [(most << 8) as f64; 7];
    full[6] = one as f64;
    assert_eq!(float(&full), Ok((6 * (most << 8) + one) as f64));
    assert!(
        float(&[f64::MAX, f64::MAX])
            .unwrap_err()
            .contains("sum of w")
    );
    assert!(float(&[1.0, f64::NAN]).unwrap_err().contains("not finite"));
    assert!(
        float(&[1.0, f64::INFINITY])
            .unwrap_err()
            .contains("not finite")
    );

    // The pairs' sums of an integer column have 38 digits.
    let half = 5 * 10_i128.pow(37);
    let decimal = |v: &[i128]| {
        let v = Weights::Integer(ColumnType::UInt64, v.to_vec());
        total(&v, Duplicates::Events).map(|w| i128::from(w[0]) | i128::from(w[1]) << 64)
    };
    assert_eq!(decimal(&[half, half - 1]), Ok(2 * half - 1));
    assert_eq!(decimal(&[-half, 1 - half]), Ok(1 - 2 * half));
    for past in [half, half + 1] {
        for sum in [[half, past], [-half, -past]] {
            assert!(decimal(&sum).unwrap_err().contains("past its type"));
        }
    }
    let integers = |v: &[i128]| {
        let v = Weights::Integer(ColumnType::Int64, v.to_vec());
        total(&v, Duplicates::Collapse)
    };
    let sum = integers(&[i64::MIN.into(), i64::MIN.into(), -1]).unwrap();
    assert_eq!(sum, [u64::MAX, u64::MAX - 1], "-2^64 - 1");
}

/// Trees whose regions cannot be walked, each refused by both results.
#[test]
fn a_tree_that_is_not_numbered_breadth_first_is_refused() {
    let g = graph(3, false, KEPT_LOOPS, &[(0, 1), (1, 2)]);
    let (bytes, tree) = stored(&g, &Weights::of(0, 2), &Nodes::of(3), &deep());
    let memory = Memory::unlimited();
    let numbered = "not numbered breadth first";
    for (parents, leaf, what) in [
        // The root's parent is not the root; a region is its own parent, comes before its
        // parent, or between the children of another.
        (&[1, 0, 0][..], [1, 2, 2], numbered),
        (&[0, 1, 1], [2, 2, 2], numbered),
        (&[0, 2, 0], [1, 1, 1], numbered),
        (&[0, 0, 0, 2, 1], [3, 4, 4], numbered),
        (&[0, 0, 1], [2, 1, 2], "a node in a region with children"),
    ] {
        let bytes = by_hand(&bytes, &tree, parents, &leaf);
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let map = StoredMap::find(&file, &tree).unwrap().unwrap();
        let settings = Settings::default();
        let m = measure::measure(&file, &map, &Counted::Pairs, &memory, settings);
        let [by_category, by_score] =
            kept().map(|k| summary::summarize(&file, &map, &k, &memory).unwrap_err());
        for e in [m.unwrap_err(), by_category, by_score] {
            assert!(e.to_string().contains(what), "{parents:?}: {e}");
        }
    }
}

/// `bytes`, a graph file, with more columns that `add` writes.
fn with_columns(bytes: &[u8], add: impl FnOnce(&mut File)) -> Vec<u8> {
    let mut w = Writer::update(MemorySource::new(bytes.to_vec())).unwrap();
    add(&mut w);
    w.commit().unwrap();
    w.into_sink().into_inner()
}

/// `bytes` with the column `name` of `scope`, of `rows` rows, all ones.
pub fn with_ones(bytes: &[u8], scope: &str, name: &str, rows: usize) -> Vec<u8> {
    with_columns(bytes, |w| {
        let old = SectionNames::new(scope, name);
        for section in [old.column, old.layout, old.stats] {
            w.remove(&section).unwrap();
        }
        add_numbers(w, scope, name, ColumnType::Float64, &vec![(1.0, 1); rows]);
    })
}

#[test]
fn what_cannot_be_counted_or_summarized_is_refused_by_name() {
    let g = graph(3, false, KEPT_LOOPS, &[(0, 1), (1, 2)]);
    let weights = Weights::of(0, 2);
    let (bytes, tree) = stored(&g, &weights, &Nodes::of(3), &deep());
    let bytes = with_columns(&bytes, |w| {
        add_numbers(w, "nodes", "wide", DECIMAL_OF_SUMS, &[(0.0, 1); 3]);
        let time = ColumnType::Timestamp(TimeUnit::Second);
        let spec = ColumnSpec::new("time", time, 3);
        write_column(w, "nodes", &spec, &[1_i64, 2, 3][..], None).unwrap();
        let pairs = "adjacency.out.pair";
        add_numbers(w, pairs, "short", ColumnType::Int64, &[(0.0, 1); 3]);
        add_numbers(w, pairs, "long", ColumnType::Int64, &[(0.0, 1); 5]);
    });
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    let memory = Memory::unlimited();
    let sum = |map: &StoredMap<'_, _>, file: &Container<_>, column: &str| {
        let c = Counted::Sum(column.into());
        let e = measure::measure(file, map, &c, &memory, Settings::default()).unwrap_err();
        e.to_string()
    };
    for (column, what) in [
        ("price", "no column price"),
        ("short", "another length than the pairs"),
        ("long", "another length than the pairs"),
    ] {
        let e = sum(&map, &file, column);
        assert!(e.contains(what), "{e}");
    }
    let mut p = Parts::of(&map, &file, &tree);
    p.membership.pop();
    p.head[1] -= 1;
    let other = p.written(&bytes, &tree);
    let other = Container::open(MemorySource::new(&other[..])).unwrap();
    let smaller = StoredMap::find(&other, &tree).unwrap().unwrap();
    let e = sum(&smaller, &other, "w");
    assert!(e.contains("a tree of another graph"), "{e}");
    let two = by_hand(&bytes, &tree, &[0, 0, 0], &[1, 2, 2]);
    let two = Container::open(MemorySource::new(&two[..])).unwrap();
    let mut p = Parts::of(&StoredMap::find(&two, &tree).unwrap().unwrap(), &two, &tree);
    p.siblings.retain(|&(a, b), _| a < b);
    let once = p.written(&bytes, &tree);
    let once = Container::open(MemorySource::new(&once[..])).unwrap();
    let e = sum(&StoredMap::find(&once, &tree).unwrap().unwrap(), &once, "w");
    assert!(e.contains("does not hold each pair twice"), "{e}");

    let [category, score] = kept();
    for (k, what) in [
        (Kept { k: 0, ..score }, "keeps nothing"),
        (
            Kept {
                column: "price",
                ..score
            },
            "no column price",
        ),
        (
            Kept {
                column: "country",
                ..score
            },
            "not of integers or floats",
        ),
        (
            Kept {
                column: "wide",
                ..score
            },
            "not of integers or floats",
        ),
        (
            Kept {
                column: "time",
                ..score
            },
            "not of integers or floats",
        ),
        (
            Kept {
                column: "score",
                ..category
            },
            "not of text",
        ),
        (
            Kept {
                scope: "adjacency.out.pair",
                column: "w",
                ..score
            },
            "a row per node",
        ),
    ] {
        let e = summary::summarize(&file, &map, &k, &memory).unwrap_err();
        assert!(e.to_string().contains(what), "{k:?}: {e}");
    }
}

/// The highest nodes of the root by a column of each type, whose values have both ends of the
/// type among them, against a sort of the values.
#[test]
fn a_score_of_any_type_ranks_as_its_value() {
    const N: u32 = 40;
    let rows: Vec<_> = (0..N - 1).map(|v| (v, v + 1)).collect();
    let g = graph(N, false, KEPT_LOOPS, &rows);
    let (bytes, tree) = stored(&g, &Weights::of(0, g.rows()), &Nodes::of(N), &deep());
    let types = [
        (ColumnType::Int8, i8::MIN.into(), i8::MAX.into()),
        (ColumnType::Int16, i16::MIN.into(), i16::MAX.into()),
        (ColumnType::Int32, i32::MIN.into(), i32::MAX.into()),
        (ColumnType::Int64, i64::MIN.into(), i64::MAX.into()),
        (ColumnType::UInt8, 0, u8::MAX.into()),
        (ColumnType::UInt16, 0, u16::MAX.into()),
        (ColumnType::UInt32, 0, u32::MAX.into()),
        (ColumnType::UInt64, 0, u64::MAX.into()),
        (ColumnType::Float32, -1000, 1000),
        (ColumnType::Float64, -1000, 1000),
    ];
    let columns: Vec<(String, ColumnType, Vec<i128>)> = types
        .iter()
        .map(|&(ty, lowest, highest): &(_, i128, i128)| {
            // Both ends, values near them and near 0, and ties.
            let value = |v: u32| {
                let step = i128::from(v / 8);
                match v * 5 % 4 {
                    0 => lowest + step,
                    1 => highest - step,
                    2 => step,
                    _ => (-step).max(lowest),
                }
            };
            (format!("{ty:?}"), ty, (0..N).map(value).collect())
        })
        .collect();
    let bytes = with_columns(&bytes, |w| {
        for (name, ty, values) in &columns {
            let values: Vec<_> = values.iter().map(|&x| (x as f64, x)).collect();
            add_numbers(w, "nodes", name, *ty, &values);
        }
    });
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    for (name, _, values) in &columns {
        let [_, kept] = kept();
        let kept = Kept {
            column: name,
            k: N,
            ..kept
        };
        let s = summary::summarize(&file, &map, &kept, &Memory::unlimited()).unwrap();
        let mut order: Vec<u32> = (0..N).collect();
        order.sort_by_key(|&v| std::cmp::Reverse(values[v as usize]));
        assert_eq!(plain(&s.parts)[1].1[..N as usize], order, "{name}");
    }
}

/// A graph whose tree has several levels, large enough for its lists to be shared out.
fn shared_out() -> (Graph, Vec<u8>, ResultKey) {
    let (n, rows) = nested(&[30, 6, 12], &[5, 2, 1, 0], 1);
    let g = graph(n, false, KEPT_LOOPS, &rows);
    let (bytes, tree) = stored(&g, &Weights::of(0, g.rows()), &Nodes::of(n), &deep());
    (g, bytes, tree)
}

#[test]
fn the_results_have_the_same_bytes_at_any_thread_count_and_budget() {
    let (_, bytes, tree) = shared_out();
    let run = |threads, budget: &Arc<Budget>| {
        let memory = Memory::from(Arc::clone(budget));
        let threads = NonZeroUsize::new(threads).unwrap();
        par::with_threads(threads, || with_results(&bytes, &tree, &memory).0).unwrap()
    };
    let unlimited = Arc::new(Budget::unlimited());
    let one = run(1, &unlimited);
    let tight = Arc::new(Budget::new(unlimited.peak() * 3 / 2));
    for (threads, budget) in [(4, &unlimited), (16, &tight), (16, &unlimited), (1, &tight)] {
        let limit = budget.limit();
        assert!(
            run(threads, budget) == one,
            "{threads} threads, budget {limit}"
        );
    }
}

/// The purposes of what a result declares: a reservation of all it needs, freed before its
/// first buffer.
const DECLARED: [&str; 2] = ["measure", "summary"];

/// An unlimited budget that counts the buffers a result holds, and not what it declares.
#[derive(Default)]
struct Buffers {
    held: AtomicU64,
    peak: AtomicU64,
    /// The readers of the edge map that wait for each other, each with its first batch, so
    /// that a pass on as many threads holds them all at once; and those made since the sums
    /// of the pass, which come before it.
    readers: usize,
    made: Mutex<Option<usize>>,
    all: Condvar,
}

impl MemoryAccountant for Buffers {
    fn try_reserve(
        &self,
        purpose: &'static str,
        _: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        if !DECLARED.contains(&purpose) {
            let held = self.held.fetch_add(bytes, Relaxed) + bytes;
            self.peak.fetch_max(held, Relaxed);
        }
        if purpose == "map amounts" {
            *self.made.lock().unwrap() = Some(0);
        }
        if purpose == "edge-map decode batch" {
            let mut made = self.made.lock().unwrap();
            *made = made.map(|made| made + 1);
            self.all.notify_all();
            // A pass that makes fewer goes on, and its peak is too low.
            let limit = Duration::from_secs(20);
            let few = |made: &mut Option<usize>| made.is_some_and(|made| made < self.readers);
            drop(self.all.wait_timeout_while(made, limit, few).unwrap());
        }
        Ok(())
    }

    fn release(&self, purpose: &'static str, _: MemoryKind, bytes: u64) {
        if !DECLARED.contains(&purpose) {
            self.held.fetch_sub(bytes, Relaxed);
        }
    }

    fn available(&self) -> u64 {
        u64::MAX
    }
}

/// The bytes that `work` needs, as its refusals say: what it held when it was refused, and
/// what it asked for. The first says the index of the graph, the last all the rest.
fn needed<T: std::fmt::Debug>(
    work: impl Fn(&Memory) -> Result<T, HierarchyError>,
    budget: impl Fn(u64) -> Budget,
) -> u64 {
    let mut limit = 0;
    loop {
        match work(&Memory::from(Arc::new(budget(limit)))) {
            Err(HierarchyError::Graph(Error::Memory(MemoryError::Budget(e)))) => {
                let need = limit - e.available + e.needed;
                assert!(need > limit, "{e} in {limit}");
                limit = need;
            }
            Err(e) => panic!("in {limit}: {e}"),
            Ok(_) => return limit,
        }
    }
}

/// Runs `work` in the memory it declares, and in one byte less, where it is refused and names
/// what it needs. Returns that and the most its buffers hold.
fn declared<T: PartialEq + std::fmt::Debug>(
    work: impl Fn(&Memory) -> Result<T, HierarchyError>,
) -> (u64, u64) {
    let need = needed(&work, Budget::new);
    match work(&Memory::from(Arc::new(Budget::new(need - 1)))) {
        Err(HierarchyError::Graph(Error::Memory(MemoryError::Budget(e)))) => {
            assert_eq!(need - 1 - e.available + e.needed, need);
        }
        other => panic!("in a byte less than {need}: {other:?}"),
    }
    let buffers = Arc::new(Buffers::default());
    let free = work(&Memory::new(buffers.clone())).unwrap();
    let budget = Memory::from(Arc::new(Budget::new(need)));
    assert_eq!(work(&budget).unwrap(), free);
    // Arrays of whole pages take more, which the need has too.
    static GLOBAL: Global = Global;
    let pages = Pages::new("pages", &GLOBAL).with_rounding(|| Rounding {
        from: 1,
        page: 4096,
    });
    needed(
        |memory| {
            let paged = work(memory)?;
            assert_eq!(paged, free);
            Ok(paged)
        },
        |limit| Budget::new(limit).with_pages(pages),
    );
    (need, buffers.peak.load(Relaxed))
}

/// A declaration one buffer short, or one buffer too long, fails here.
#[test]
fn a_measure_runs_in_the_memory_it_declares_and_is_refused_below_it() {
    let (n, rows) = nested(&[30, 6, 12], &[5, 2, 1, 0], 1);
    let settings = Settings {
        batch_entries: 64,
        ..Settings::default()
    };
    // What the pass declares and does not use here: the blocks that hubs would add.
    let spare = 4 * (u64::from(n.div_ceil(4 * block_nodes(n))) - 1);
    let collapse = Semantics {
        duplicates: Duplicates::Collapse,
        ..KEPT_LOOPS
    };
    for directed in [false, true] {
        let g = graph(n, directed, collapse, &rows);
        // An amount of one word more than its sum, of two and of four words; and of fewer.
        for weights in [3, 6, 0] {
            let weights = Weights::of(weights, g.rows());
            let (deep, tree) = stored(&g, &weights, &Nodes::of(n), &deep());
            // More pairs of siblings than regions, and none.
            let leaves: Vec<u32> = (0..n).map(|v| 1 + v % 60).collect();
            let wide = by_hand(&deep, &tree, &[0; 61], &leaves);
            let one = by_hand(&deep, &tree, &[0], &vec![0; n as usize]);
            for bytes in [&deep, &wide, &one] {
                let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
                let map = StoredMap::find(&file, &tree).unwrap().unwrap();
                for c in &counted() {
                    let (need, peak) = declared(|memory| {
                        measure::measure(&file, &map, c, memory, settings).map(|m| plain(&m.parts))
                    });
                    // Past the pass, it holds arrays of known lengths only. Which of the
                    // two has the peak depends on the target: a batch takes less on 32 bits.
                    // The root alone has no siblings, and the reader has room for a short list.
                    let list = 4 * (Adjacency::part_entries(0, 0) - Batch::entries_for(0)) as u64;
                    let alone = map.regions() == 1 && peak + list == need;
                    let exact = peak == need || peak + spare == need || alone;
                    assert!(exact, "{c}, {} regions: {peak} of {need}", map.regions());
                }
            }
        }
    }
}

/// The pass over the lists has a reader on each thread, whose batch holds the longest list.
#[test]
fn a_measure_declares_a_batch_for_each_thread_that_holds_the_longest_list() {
    const LEAVES: u32 = 3000;
    let rows: Vec<_> = (1..=LEAVES).map(|v| (0, v)).collect();
    let g = graph(LEAVES + 1, false, KEPT_LOOPS, &rows);
    let weights = Weights::of(0, g.rows());
    let (bytes, tree) = stored(&g, &weights, &Nodes::of(g.n), &MapOptions::default());
    let bytes = by_hand(&bytes, &tree, &[0], &vec![0; g.n as usize]);
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    let need = |threads, chunk_entries, batch_entries| {
        let settings = Settings {
            chunk_entries,
            batch_entries,
            ..Settings::default()
        };
        let work = |memory: &Memory| {
            measure::measure(&file, &map, &Counted::Pairs, memory, settings)
                .map(|m| plain(&m.parts))
        };
        let threads = NonZeroUsize::new(threads).unwrap();
        par::with_threads(threads, || declared(work).0).unwrap()
    };
    let batch =
        |entries| Compressed::batch_bytes(g.n, 2 * u64::from(LEAVES), LEAVES, entries as usize);
    let one = need(1, 1, 64);
    assert_eq!(need(4, 1, 64), one + 3 * batch(LEAVES), "a task a block");
    assert_eq!(need(4, 1 << 16, 64), one, "one task");
    let three = u64::from(LEAVES);
    assert_eq!(need(4, three, 64), one + 2 * batch(LEAVES), "three tasks");
    // A batch of more entries than the longest list has at most all of them.
    let large = need(1, 1, 1 << 13);
    assert_eq!(large, one + batch(2 * LEAVES) - batch(LEAVES));
    let middle = need(1, 1, LEAVES as usize + 100);
    assert_eq!(middle, one + batch(LEAVES + 100) - batch(LEAVES));
}

/// On four threads the pass holds four readers and nothing else that one thread does not: a
/// buffer of the edge map that only several threads hold fails here.
#[test]
fn a_measure_holds_on_several_threads_what_it_declares() {
    const THREADS: usize = 4;
    let (n, rows) = nested(&[30, 6, 12], &[5, 2, 1, 0], 1);
    let g = graph(n, false, KEPT_LOOPS, &rows);
    let (bytes, tree) = stored(&g, &Weights::of(0, g.rows()), &Nodes::of(n), &deep());
    let bytes = by_hand(&bytes, &tree, &[0], &vec![0; n as usize]);
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    // A task for each block, and batches smaller than the room for the ends of the lists
    // that a reader starts with.
    let settings = Settings {
        chunk_entries: 1,
        batch_entries: 64,
        ..Settings::default()
    };
    let work = |memory: &Memory| measure::measure(&file, &map, &Counted::Pairs, memory, settings);
    let run = |memory: &Memory| {
        let threads = NonZeroUsize::new(THREADS).unwrap();
        par::with_threads(threads, || work(memory).map(drop)).unwrap()
    };
    let need = needed(run, Budget::new);
    let buffers = Arc::new(Buffers {
        readers: THREADS,
        ..Buffers::default()
    });
    run(&Memory::new(buffers.clone())).unwrap();
    // The blocks that hubs would add.
    let spare = 4 * (u64::from(n.div_ceil(4 * block_nodes(n))) - 1);
    assert_eq!(buffers.peak.load(Relaxed) + spare, need);
}

/// A declaration one buffer short, or one buffer too long, fails here.
#[test]
fn a_summary_runs_in_the_memory_it_declares_and_is_refused_below_it() {
    let (g, _, tree) = shared_out();
    let mut nodes = Nodes::of(g.n);
    for text in &mut nodes.text {
        text.get_or_insert("fr");
    }
    let (deep, _) = stored(&g, &Weights::of(0, g.rows()), &nodes, &deep());
    let leaves: Vec<u32> = (0..g.n).map(|v| 1 + v % 200).collect();
    let flat = by_hand(&deep, &tree, &[0; 201], &leaves);
    for (bytes, flat) in [(&deep, false), (&flat, true)] {
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let map = StoredMap::find(&file, &tree).unwrap().unwrap();
        // Before it reads anything it does not know the widest level, here all regions but
        // the root, nor that a text is twice in the dictionary.
        let spare = 12 * if flat { 1 } else { u64::from(map.regions()) } + 4;
        for kept in kept() {
            for k in [1, 40] {
                let kept = Kept { k, ..kept };
                let (need, peak) = declared(|memory| {
                    summary::summarize(&file, &map, &kept, memory).map(|s| plain(&s.parts))
                });
                assert!(
                    (need - spare..=need).contains(&peak),
                    "{kept:?}: {peak} of {need}"
                );
            }
        }
    }
}

/// Every part of every result, with one value that is one too many.
#[test]
fn check_finds_a_wrong_amount_and_a_wrong_count() {
    let (_, bytes, tree) = shared_out();
    let (bytes, keys) = with_results(&bytes, &tree, &Memory::unlimited());
    let report = checked(&bytes);
    assert!(report.is_intact(), "{report:?}");
    let seen = |what: &str| report.unchecked.iter().any(|u| u.contains(what));
    assert!(
        !seen("measure") && !seen("summary"),
        "{:?}",
        report.unchecked
    );
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let mut parts = 0;
    for key in &keys {
        let name = key.section_name().unwrap();
        for e in file.entries() {
            let Some(part) = e.name.strip_prefix(&format!("{name}/")) else {
                continue;
            };
            let mut section = vec![0; e.len as usize];
            file.section(&e.name)
                .unwrap()
                .read_at(0, &mut section)
                .unwrap();
            let last = section.len() - 8;
            section[last] ^= 1;
            let report = checked(&forged(&bytes, key, part, section));
            assert!(
                report
                    .problems
                    .iter()
                    .any(|p| p.what.contains("that are not those")),
                "{}: {report:?}",
                e.name
            );
            parts += 1;
        }
    }
    assert_eq!(parts, 3 * 3 + 3 + 2);
}

/// A root whose lengths are right and whose type is not that of the graph's amounts, or
/// whose direction or number of values is not that of the parts.
#[test]
fn check_finds_a_wrong_root() {
    let g = graph(6, false, KEPT_LOOPS, &[(0, 1), (1, 2), (3, 4), (0, 5)]);
    // Decimals of scale -2.
    let weights = Weights::of(5, g.rows());
    let (bytes, tree) = stored(&g, &weights, &Nodes::of(6), &deep());
    let (bytes, keys) = with_results(&bytes, &tree, &Memory::unlimited());
    assert!(checked(&bytes).is_intact());
    let [pairs, _, sum, category, score] = &keys[..] else {
        panic!("{keys:?}");
    };
    let not_those = "that are not those";
    for (key, at, value, what) in [
        (sum, 4, 2, not_those),
        (pairs, 3, 3, not_those),
        (pairs, 2, 1, "the part out is missing"),
        (pairs, 2, 2, "a root that cannot be"),
        (category, 1, K.into(), ""),
        (category, 1, u64::from(K) + 1, "is of another length"),
        (score, 1, u64::from(K) - 1, "is of another length"),
    ] {
        let wrong = reheaded(&bytes, key, |head| head[at] = value);
        let problems = checked(&wrong).problems;
        let found = problems.iter().any(|p| p.what.contains(what));
        assert_eq!(found, !what.is_empty(), "{at}, {value}: {problems:?}");
    }
    for key in [pairs, score] {
        let problems = checked(&reheaded(&bytes, key, |head| head.push(0))).problems;
        let what = "a root that cannot be";
        assert!(
            problems.iter().any(|p| p.what.contains(what)),
            "{problems:?}"
        );
    }
}

/// A record that asks for far more values than its result holds: it is damaged, and the
/// check does not ask for the memory of so many.
#[test]
fn check_finds_a_record_with_another_k_before_the_work() {
    let g = graph(6, false, KEPT_LOOPS, &[(0, 1), (1, 2), (3, 4), (0, 5)]);
    let (bytes, tree) = stored(&g, &Weights::of(0, g.rows()), &Nodes::of(6), &deep());
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    let [_, kept] = kept();
    let s = summary::summarize(&file, &map, &kept, &Memory::unlimited()).unwrap();
    let many = Kept { k: 1 << 30, ..kept };
    let key = summary::key(file.graph_identity().unwrap(), &tree, &many).unwrap();
    let wrong = with_columns(&bytes, |w| summary::store(w, &key, &about(), &s).unwrap());
    let source = MemorySource::new(&wrong[..]);
    let mut report = verify(&source, Depth::Deep, &Memory::unlimited()).unwrap();
    let little = Memory::from(Arc::new(Budget::new(1 << 20)));
    hierarchy::check(&Container::open(&source).unwrap(), &little, &mut report).unwrap();
    let what = "another k than its record";
    assert!(
        report.problems.iter().any(|p| p.what.contains(what)),
        "{report:?}"
    );
}

/// The amounts of an undirected graph under the names of a directed one. The tree has as many
/// pairs of siblings as regions, so every part has a length that can be.
#[test]
fn check_finds_amounts_of_the_other_direction() {
    let g = graph(6, false, KEPT_LOOPS, &[(0, 1), (1, 2), (3, 4), (0, 5)]);
    let (bytes, tree) = stored(&g, &Weights::of(0, g.rows()), &Nodes::of(6), &deep());
    let bytes = by_hand(&bytes, &tree, &[0, 0, 0, 0, 0, 1, 1], &[5, 6, 2, 3, 4, 2]);
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    let (c, memory) = (Counted::Pairs, Memory::unlimited());
    let m = measure::measure(&file, &map, &c, &memory, Settings::default()).unwrap();
    let parts: BTreeMap<_, _> = plain(&m.parts).into_iter().collect();
    let key = measure::key(file.graph_identity().unwrap(), &tree, &c).unwrap();
    let wrong = with_columns(&bytes, |w| {
        w.add_result(&key, &about(), &[7_u64, 7, 1, 0, 0]).unwrap();
        for (name, of) in [
            ("internal", "internal"),
            ("out", "external"),
            ("in", "matrix"),
            ("matrix.out", "matrix"),
            ("matrix.in", "matrix"),
        ] {
            w.add_result_part(&key, name, parts[of].iter().copied())
                .unwrap();
        }
    });
    let problems = checked(&wrong).problems;
    let what = "amounts that are not those of the graph";
    assert!(
        problems.iter().any(|p| p.what.contains(what)),
        "{problems:?}"
    );
}

/// Two trees in one file: each result is checked against the one its record names.
#[test]
fn check_takes_the_tree_of_each_result() {
    let g = graph(6, false, KEPT_LOOPS, &[(0, 1), (1, 2), (3, 4), (0, 5)]);
    let (bytes, deep) = stored(&g, &Weights::of(0, g.rows()), &Nodes::of(6), &deep());
    let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
    let map = StoredMap::find(&file, &deep).unwrap().unwrap();
    let flat = map::key(file.graph_identity().unwrap(), &MapOptions::default()).unwrap();
    let both = Parts::of(&map, &file, &deep).written(&bytes, &flat);
    let mut both = by_hand(&both, &flat, &[0, 0, 0], &[1, 2, 1, 2, 1, 2]);
    let mut keys = Vec::new();
    for tree in [&deep, &flat] {
        let (bytes, more) = with_results(&both, tree, &Memory::unlimited());
        both = bytes;
        keys.extend(more);
    }
    let report = checked(&both);
    // The tree made by hand has not the counts of the graph; that is another check.
    let wrong = |p: &&Problem| p.what.contains("that are not those");
    assert_eq!(report.problems.iter().find(wrong).map(|p| &p.what), None);
    for key in &keys {
        let name = key.section_name().unwrap();
        assert!(!report.unchecked.iter().any(|u| u.starts_with(&name)));
    }
}

/// A file that is read, not held in memory: its results are not checked, and not wrong.
#[test]
fn check_says_what_it_cannot_check() {
    let (_, bytes, tree) = shared_out();
    let (bytes, keys) = with_results(&bytes, &tree, &Memory::unlimited());
    let read = Faulty::new(MemorySource::new(bytes), FaultPlan::NONE);
    let memory = Memory::unlimited();
    let mut report = verify(&read, Depth::Deep, &memory).unwrap();
    hierarchy::check(&Container::open(&read).unwrap(), &memory, &mut report).unwrap();
    assert!(report.is_intact(), "{report:?}");
    for key in keys.iter().chain([&tree]) {
        let start = format!("{}: the file is not in memory", key.section_name().unwrap());
        assert!(
            report.unchecked.iter().any(|u| u.starts_with(&start)),
            "{start}"
        );
    }
}

/// A result of a tree or of a column that the file holds no more is not served, and not
/// called wrong; the others are.
#[test]
fn a_result_of_another_tree_or_column_is_stale() {
    let (g, bytes, tree) = shared_out();
    let (bytes, keys) = with_results(&bytes, &tree, &Memory::unlimited());
    let served = |bytes: &[u8]| {
        let file = Container::open(MemorySource::new(bytes)).unwrap();
        let (memory, report) = (Memory::unlimited(), checked(bytes));
        let (measures, summaries) = keys.split_at(counted().len());
        let measures = measures
            .iter()
            .map(|key| (key, Measure::find(&file, key, &memory).unwrap().is_some()));
        let summaries = summaries
            .iter()
            .map(|key| (key, Summary::find(&file, key, &memory).unwrap().is_some()));
        let served = measures.chain(summaries).map(|(key, served)| {
            let start = format!("{}: stale", key.section_name().unwrap());
            let stale = report.unchecked.iter().any(|u| u.starts_with(&start));
            assert_ne!(stale, served, "{key:?}");
            let wrong = |p: &Problem| p.section == key.section_name().ok();
            assert!(!report.problems.iter().any(wrong), "{report:?}");
            served
        });
        served.collect::<Vec<_>>()
    };
    assert_eq!(served(&bytes), [true; 5]);
    let tree = by_hand(&bytes, &tree, &[0, 0], &vec![1; g.n as usize]);
    assert_eq!(served(&tree), [false; 5]);
    let entries = 2 * rows_of(&g).len();
    let weights = with_ones(&bytes, "adjacency.out.pair", "w", entries);
    assert_eq!(served(&weights), [true, true, false, true, true]);
    let scores = with_ones(&bytes, "nodes", "score", g.n as usize);
    assert_eq!(served(&scores), [true, true, true, true, false]);
}

#[test]
fn a_failing_write_leaves_no_result_or_all_of_it() {
    let g = graph(3, false, KEPT_LOOPS, &[(0, 1), (1, 2)]);
    let (base, tree) = stored(&g, &Weights::of(0, 2), &Nodes::of(3), &deep());
    let file = Container::open(MemorySource::new(&base[..])).unwrap();
    let graph = file.graph_identity().unwrap();
    let map = StoredMap::find(&file, &tree).unwrap().unwrap();
    let memory = Memory::unlimited();
    let c = Counted::Sum("w".into());
    let m = measure::measure(&file, &map, &c, &memory, Settings::default()).unwrap();
    let [k, _] = kept();
    let s = summary::summarize(&file, &map, &k, &memory).unwrap();
    let keys = [
        measure::key(graph, &tree, &c).unwrap(),
        summary::key(graph, &tree, &k).unwrap(),
    ];
    let work = |sink: &mut Faulty<MemorySource<Vec<u8>>>| -> Result<(), String> {
        let mut w = Writer::update(sink).map_err(|e| e.to_string())?;
        // A writer whose part failed must refuse to commit, even when the error is dropped.
        let first = measure::store(&mut w, &keys[0], &about(), &m);
        let second = summary::store(&mut w, &keys[1], &about(), &s);
        w.commit().map_err(|e| e.to_string())?;
        first.and(second).map_err(|e| e.to_string())
    };
    let mut counter = Faulty::new(MemorySource::new(base.clone()), FaultPlan::NONE);
    work(&mut counter).unwrap();
    for at in 0..counter.ops() {
        let mut sink = Faulty::new(MemorySource::new(base.clone()), FaultPlan::at(at));
        let outcome = work(&mut sink);
        for bytes in [sink.durable().to_vec(), sink.into_inner().into_inner()] {
            let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let found = keys
                .each_ref()
                .map(|k| file.find_result(k).unwrap().is_some());
            assert!(
                outcome.is_ok() || bytes != base || found == [false; 2],
                "{at}"
            );
            // A commit cut short is noted, and what it was made on is whole.
            assert_eq!(checked(&bytes).problems, [], "{at}");
        }
    }
}
