// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The metadata (§ 2.2, § 5.3, § 5.6): what the map says of its data. The writer writes
//! the types of this module as JSON; [`Metadata::parse`] reads them back and is the one
//! check of the text, for the writer and for every reader that opens a map.
//!
//! Of an object whose name this version does not know, a reader keeps what it shows of it
//! (`Later`), and [`Metadata::unknown`] names it for the user. The JSON is read in place:
//! no tree of it is built, so what an open holds is a small multiple of the text (§ 9):
//! [`bound`](super::bound) has the sum, and every list here is allocated once, at its size.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::{Range, RangeInclusive};

use everygraph_core::hex;
use serde::de::{
    self, DeserializeOwned, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor,
};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::bound::METADATA;
use super::wide::{Ends, Wide};
use super::write::MapInfo;
use super::{EgmapError, Element, VERSION, check_version, malformed};

/// A JSON object to write.
type Object = serde_json::Map<String, Value>;

const FORMAT: &str = "everygraph-egmap";
/// No key starts so (§ 2.2): `serde_json` takes such a key for its own, and stops at one in
/// a value that it skips.
const RESERVED: &str = "$serde_json::";
/// The deepest that objects and arrays nest (§ 2.2).
const MAX_DEPTH: u32 = 64;
/// The most characters of the `<name>` of a measure or a layer.
const MAX_NAME: usize = 12;
/// The most bytes of the name of a type of node.
const MAX_TYPE: usize = 255;
/// The most bytes of a kind in the legend of a category, and of a region's name.
pub(crate) const MAX_TEXT: usize = 1024;
/// The most kinds of a category and bins of a layer of numbers.
pub(crate) const MAX_BINS: usize = 256;

/// The metadata of a map (§ 2.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Metadata {
    /// The graph's name.
    pub name: String,
    /// One line on what the map shows.
    pub description: String,
    /// Where the graph comes from: in a summary map, a label only.
    pub attribution: String,
    /// The pixel thresholds of the zoom rule the tiles were built with.
    pub zoom: ZoomRule,
    /// How many nodes of the map no tile holds (§ 3.1).
    pub undrawn_nodes: u64,
    /// What the map was made from.
    pub source: Source,
    /// What the map counts, the main measure first (§ 5.3).
    pub measures: Vec<Measure>,
    /// The levels of the map tree, from the top.
    pub levels: Vec<Level>,
    /// The layers by the `<name>` of their arrays (§ 5.6).
    pub layers: BTreeMap<String, Layer>,
    /// The types of the nodes, in the order of the ids of their nodes; none for a graph without.
    pub node_types: Vec<NodeType>,
}

/// A type of node: its nodes have ids that follow one another, after those of the type before
/// it (§ 2.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeType {
    /// Its name.
    pub name: String,
    /// The nodes of the map that have it.
    pub nodes: u64,
}

/// An object of a name that this version does not know, which a reader shows by its keys
/// and values (§ 2.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Later {
    /// What it is, for the user: `unit days`.
    pub what: String,
    /// The object, as the JSON text of the file.
    pub json: String,
}

impl Later {
    fn to_json(&self) -> Value {
        serde_json::from_str(&self.json).unwrap_or_default()
    }
}

/// The pixel thresholds of what is drawn (§ 3.1) that the builder chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoomRule {
    /// A region is drawn once its radius reaches this many pixels.
    pub region_px: f64,
    /// A region is open, and its children may be drawn, once its radius reaches this.
    pub open_px: f64,
    /// A node is drawn once its radius reaches this, and its region is open.
    pub node_px: f64,
    /// A region's label is no longer drawn once its radius reaches this.
    pub label_off_px: f64,
}

/// What the map was made from (§ 2.2, `source`).
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// The identity of the graph (`eg-container.md` § 6); `None` in a summary map.
    pub graph: Option<[u8; 32]>,
    /// The nodes of that graph.
    pub nodes: u64,
    /// Its stored edges.
    pub edges: u64,
    /// Whether it is directed.
    pub directed: bool,
    /// The steps that chose the part the map shows; `None` for the whole graph.
    pub view: Option<Vec<Step>>,
    /// Where the grouping that the regions come from is from.
    pub hierarchy: Origin,
    /// What a pair counted in that grouping; `None` when it counted no pair, as one from a column
    /// or from outside.
    pub weight: Option<Weight>,
    /// How the discs are placed.
    pub layout: LayoutKind,
    /// The engine's version.
    pub engine: String,
    /// The map's seed, from −2^63 to 2^64 − 1.
    pub seed: i128,
}

impl Source {
    /// Whether the map was built from the graph whose identity is `graph`, that of an
    /// open graph file; `None` for a summary map, which does not say.
    #[must_use]
    pub fn is_of(&self, graph: &[u8; 32]) -> Option<bool> {
        self.graph.as_ref().map(|g| g == graph)
    }
}

/// One step of a view (§ 2.2).
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The edges of a time window.
    Window(Box<Window>),
    /// The edges for which a filter expression is true.
    Edges(String),
    /// The nodes for which a filter expression is true.
    Nodes(String),
    /// Nodes chosen one by one.
    NodeSet {
        /// How many were chosen.
        nodes: u64,
        /// The digest of their ids; `None` in a summary map.
        digest: Option<[u8; 32]>,
    },
    /// A step, or the unit of a window, that this version does not know.
    Later(Later),
}

/// A time window (§ 2.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// The time column's name.
    pub column: String,
    /// The unit of the ends; `None` for a column of integers of its own.
    pub unit: Option<TimeUnit>,
    /// The first time in the window; `None` for an open end.
    pub from: Option<i128>,
    /// The last time in the window; `None` for an open end.
    pub to: Option<i128>,
}

/// The unit of a time since 1970-01-01T00:00:00 UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    /// Seconds.
    S,
    /// Milliseconds.
    Ms,
    /// Microseconds.
    Us,
    /// Nanoseconds.
    Ns,
}

/// Where the grouping, or the values of a layer, come from (§ 2.2, "Origins").
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// The engine computed them on what the map shows.
    Result {
        /// The operation; `map` for the map tree of the communities.
        operation: String,
        /// The column of the result, when they are one.
        column: Option<String>,
        /// The key of the result, when it is stored in the graph file.
        key: Option<[u8; 16]>,
    },
    /// A node column of the graph.
    Column {
        /// Its name.
        name: String,
        /// Its digest; `None` in a summary map.
        digest: Option<[u8; 32]>,
    },
    /// Values that the user gave and the graph does not hold.
    Outside {
        /// A label, never a path.
        name: String,
        /// The column type whose digest was taken.
        kind: String,
        /// The digest of the values; `None` in a summary map.
        digest: Option<[u8; 32]>,
    },
    /// An origin, or the type of outside values, that this version does not know.
    Later(Later),
}

/// What each pair of nodes counted in a grouping (§ 2.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Weight {
    /// 1.
    Pairs,
    /// The rows behind it.
    Events,
    /// Its sum of the edge column of this name.
    Sum(String),
    /// A weight that this version does not know.
    Later(Later),
}

/// How the discs are placed (§ 3.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    /// Each disc inside its parent's (ADR 0017).
    NestedDiscs,
    /// Each node at coordinates that the user gave.
    Coordinates,
    /// A kind that this version does not know.
    Later(Later),
}

/// What the map counts (§ 5.3).
#[derive(Clone, Debug, PartialEq)]
pub struct Measure {
    /// The `<name>` of its arrays.
    pub name: String,
    /// What an amount is.
    pub kind: MeasureKind,
    /// The least and the largest amount between two regions that the map has a line for;
    /// `None` when it has none, or when this version does not know the measure.
    pub between_regions: Option<Box<Extent>>,
    /// The same between two nodes; `None` in a summary map too.
    pub between_nodes: Option<Box<Extent>>,
}

/// The least and the largest of some amounts of a measure, both directions of a pair added
/// (§ 5.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    /// Of integers, or of decimals without their scale: each in two's complement,
    /// little-endian.
    Exact {
        /// The least.
        least: [u8; 32],
        /// The largest.
        most: [u8; 32],
    },
    /// Of `float64` amounts.
    Rounded {
        /// The least.
        least: f64,
        /// The largest.
        most: f64,
    },
}

/// What an amount of a measure is.
#[derive(Clone, Debug, PartialEq)]
pub enum MeasureKind {
    /// Each pair counts 1.
    Pairs,
    /// Each pair counts the rows behind it.
    Events,
    /// The sum of an edge column.
    Sum {
        /// The column's name.
        column: String,
        /// Its digest; `None` in a summary map.
        digest: Option<[u8; 32]>,
        /// The type of the sums.
        amount: Amount,
    },
    /// A kind or a type that this version does not know: the measure is left out.
    Later {
        /// Its kind.
        kind: String,
        /// The type of its amounts.
        amount: String,
    },
}

/// The type of a sum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    /// A decimal of 38 digits with this scale.
    Decimal128(i8),
    /// A decimal of 76 digits with this scale.
    Decimal256(i8),
    /// An exact sum rounded once.
    Float64,
}

impl MeasureKind {
    /// The element of its arrays; `None` when this version does not know the measure.
    #[must_use]
    pub const fn element(&self) -> Option<Element> {
        match self {
            Self::Pairs | Self::Events => Some(Element::U64),
            Self::Sum { amount, .. } => Some(match amount {
                Amount::Decimal128(_) => Element::I128,
                Amount::Decimal256(_) => Element::I256,
                Amount::Float64 => Element::F64,
            }),
            Self::Later { .. } => None,
        }
    }
}

/// What the file says of one level of the map tree (§ 2.2, `levels`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// The modularity of its partition, when computed.
    pub modularity: Option<f64>,
    /// The same on a shuffled graph, when computed.
    pub baseline: Option<f64>,
    /// Whether the partition is weak, when computed.
    pub weak: Option<bool>,
}

/// A layer: one value per node (§ 5.6).
#[derive(Clone, Debug, PartialEq)]
pub enum Layer {
    /// A layer of a type that this version knows.
    Known(Box<KnownLayer>),
    /// A layer of this type, which this version does not know: it is left out.
    Later(String),
}

/// What the file says of a layer of a type that this version knows (§ 5.6).
#[derive(Clone, Debug, PartialEq)]
pub struct KnownLayer {
    /// The name a reader shows.
    pub title: String,
    /// Where the values come from.
    pub origin: Origin,
    /// Their type.
    pub values: LayerType,
    /// Their unit.
    pub unit: Option<String>,
    /// Whether a statistic of it is not exact, which a reader shows.
    pub approximate: bool,
}

/// The type of the values of a layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerType {
    /// `u8`.
    Uint8,
    /// `u16`.
    Uint16,
    /// `u32`.
    Uint32,
    /// `u64`.
    Uint64,
    /// `i32`.
    Int32,
    /// `i64`.
    Int64,
    /// Binary32.
    Float32,
    /// Binary64.
    Float64,
    /// A decimal of 38 digits with this scale.
    Decimal128(i8),
    /// A decimal of 76 digits with this scale.
    Decimal256(i8),
    /// One of these kinds, at most 256.
    Category(Vec<String>),
}

impl LayerType {
    /// The element of its values.
    #[must_use]
    pub const fn element(&self) -> Element {
        match self {
            Self::Uint8 | Self::Category(_) => Element::U8,
            Self::Uint16 => Element::U16,
            Self::Uint32 => Element::U32,
            Self::Uint64 => Element::U64,
            Self::Int32 => Element::I32,
            Self::Int64 => Element::I64,
            Self::Float32 => Element::F32,
            Self::Float64 => Element::F64,
            Self::Decimal128(_) => Element::I128,
            Self::Decimal256(_) => Element::I256,
        }
    }

    /// The element of the sum over a region's nodes.
    pub(super) const fn sum(&self) -> Element {
        self.element().sum()
    }

    const fn name(&self) -> &'static str {
        match self {
            Self::Uint8 => "uint8",
            Self::Uint16 => "uint16",
            Self::Uint32 => "uint32",
            Self::Uint64 => "uint64",
            Self::Int32 => "int32",
            Self::Int64 => "int64",
            Self::Float32 => "float32",
            Self::Float64 => "float64",
            Self::Decimal128(_) => "decimal128",
            Self::Decimal256(_) => "decimal256",
            Self::Category(_) => "category",
        }
    }
}

impl TimeUnit {
    const ALL: [(Self, &'static str); 4] = [
        (Self::S, "s"),
        (Self::Ms, "ms"),
        (Self::Us, "us"),
        (Self::Ns, "ns"),
    ];

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(u, _)| *u == self)
            .map_or("", |u| u.1)
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, n)| *n == name).map(|u| u.0)
    }
}

/// Puts `value` under `key` when there is one.
fn put(o: &mut Object, key: &str, value: Option<impl Into<Value>>) {
    if let Some(v) = value {
        o.insert(key.to_owned(), v.into());
    }
}

/// The object of `value`, which `json!` made as one.
fn object(value: Value) -> Object {
    match value {
        Value::Object(o) => o,
        _ => Object::new(),
    }
}

/// Appends the JSON object of `entries`, one or more, of which `write` appends each value.
fn write_object<K: AsRef<str>>(
    text: &mut String,
    entries: impl IntoIterator<Item = (K, Value)>,
    write: impl Fn(&mut String, &str, Value),
) {
    let mut before = '{';
    for (key, value) in entries {
        text.push(before);
        before = ',';
        write_value(text, key.as_ref().into());
        text.push(':');
        write(text, key.as_ref(), value);
    }
    text.push('}');
}

/// Appends `value`, with the keys of each object in it in byte order.
fn write_value(text: &mut String, mut value: Value) {
    value.sort_all_objects();
    text.push_str(&value.to_string());
}

impl Metadata {
    /// The text of the JSON object of § 2.2, its keys in byte order. The layers can be most of
    /// it: it holds the tree of one of them at a time, which takes many times its text.
    #[must_use]
    pub fn to_text(&self) -> String {
        let z = &self.zoom;
        let levels: Vec<Value> = self
            .levels
            .iter()
            .map(|l| json!({"modularity": l.modularity, "baseline": l.baseline, "weak": l.weak}))
            .collect();
        let mut o = object(json!({
            "format": FORMAT,
            "version": format!("{}.{}", VERSION[0], VERSION[1]),
            "name": self.name,
            "description": self.description,
            "attribution": self.attribution,
            "zoom": {
                "region_px": z.region_px,
                "open_px": z.open_px,
                "node_px": z.node_px,
                "label_off_px": z.label_off_px,
            },
            "undrawn_nodes": self.undrawn_nodes,
            "source": self.source.to_json(),
            "measures": self.measures.iter().map(Measure::to_json).collect::<Vec<_>>(),
            "levels": levels,
        }));
        let layers = "layers";
        if !self.layers.is_empty() {
            o.insert(layers.into(), Value::Null);
        }
        if !self.node_types.is_empty() {
            let types = self.node_types.iter();
            let types = types.map(|t| json!({"name": t.name, "nodes": t.nodes}));
            o.insert("node_types".into(), types.collect::<Vec<_>>().into());
        }
        // Another crate of a build can make `serde_json` keep the order of insertion: the
        // bytes of a map do not follow from what it is built with.
        o.sort_keys();
        let mut text = String::new();
        write_object(&mut text, o, |text, key, value| {
            if key == layers {
                let layers = self.layers.iter().map(|(name, l)| (name, l.to_json()));
                write_object(text, layers, |text, _, layer| write_value(text, layer));
            } else {
                write_value(text, value);
            }
        });
        text
    }

    /// The type of node `node`, in a map that says it.
    #[must_use]
    pub fn type_of(&self, node: u32) -> Option<&NodeType> {
        let mut end = 0;
        self.node_types.iter().find(|t| {
            end += t.nodes;
            u64::from(node) < end
        })
    }

    /// The ids of the nodes of the type `name`, in a map that has it.
    #[must_use]
    pub fn nodes_of(&self, name: &str) -> Option<Range<u64>> {
        let mut end = 0;
        self.node_types.iter().find_map(|t| {
            let first = end;
            end += t.nodes;
            (t.name == name).then_some(first..end)
        })
    }

    /// The names that this version does not know, for the user (§ 2.2): each what it is
    /// and its name, in the order of the text. One at a time: a file can have 150,000.
    pub fn unknown(&self) -> impl Iterator<Item = String> {
        let steps = self.source.view.iter().flatten().filter_map(|s| match s {
            Step::Later(later) => Some(format!("view: {}", later.what)),
            _ => None,
        });
        let hierarchy = match &self.source.hierarchy {
            Origin::Later(later) => Some(format!("hierarchy: {}", later.what)),
            _ => None,
        };
        let weight = match &self.source.weight {
            Some(Weight::Later(later)) => Some(format!("weight: {}", later.what)),
            _ => None,
        };
        let layout = match &self.source.layout {
            LayoutKind::Later(later) => Some(format!("layout: {}", later.what)),
            _ => None,
        };
        let measures = self.measures.iter().filter_map(|m| match &m.kind {
            MeasureKind::Later { kind, amount } => {
                Some(format!("measure {}: kind {kind}, type {amount}", m.name))
            }
            _ => None,
        });
        let layers = self.layers.iter().filter_map(|(name, layer)| match layer {
            Layer::Later(kind) => Some(format!("layer {name}: type {kind}")),
            Layer::Known(known) => match &known.origin {
                Origin::Later(later) => Some(format!("layer {name}: {}", later.what)),
                _ => None,
            },
        });
        steps
            .chain(hierarchy)
            .chain(weight)
            .chain(layout)
            .chain(measures)
            .chain(layers)
    }

    /// The measure a reader shows first: the first that this version knows, `None` when
    /// it knows none.
    #[must_use]
    pub fn main_measure(&self) -> Option<&Measure> {
        self.measures.iter().find(|m| m.kind.element().is_some())
    }

    /// Reads and checks the metadata of a map whose section table says `info` (§ 2.2,
    /// "The check").
    pub(super) fn parse(text: &str, info: &MapInfo) -> Result<Self, EgmapError> {
        fingerprint(text)
            .map_err(|e| malformed(format!("the metadata is not the JSON of § 2.2: {e}")))?;
        let m = At::new("", text.trim_ascii_start())?;
        if m.text("format")? != FORMAT {
            return Err(m.bad("format", "\"everygraph-egmap\""));
        }
        let version = m.text("version")?;
        let number = |n: &str| n.parse::<u16>().ok().filter(|v| v.to_string() == n);
        let found = version
            .split_once('.')
            .and_then(|(major, minor)| Some([number(major)?, number(minor)?]));
        check_version(found.ok_or_else(|| m.bad("version", "two numbers and a point"))?)?;
        let summary = info.summary > 0;
        if summary {
            m.no_fingerprint()?;
        }
        let zoom = m.object("zoom")?;
        let undrawn_nodes = m.count("undrawn_nodes")?;
        if undrawn_nodes > info.nodes || (summary && undrawn_nodes < info.nodes) {
            return Err(m.bad(
                "undrawn_nodes",
                "at most the nodes, or all in a summary map",
            ));
        }
        let measures = parse_measures(&m, summary)?;
        let blank = Level {
            modularity: None,
            baseline: None,
            weak: None,
        };
        let levels = m.list("levels", blank, |level| {
            let l = At::new("levels", level)?;
            Ok(Level {
                modularity: l.read("modularity", "a number")?,
                baseline: l.read("baseline", "a number")?,
                weak: l.read("weak", "true, false or null")?,
            })
        })?;
        let mut layers = BTreeMap::new();
        if m.has("layers")? {
            let all = m.object("layers")?;
            each(all.text, |name, layer| {
                check_name(name)?;
                let layer = At::new(&all.path(name), layer)?;
                layers.insert(name.to_owned(), parse_layer(&layer, summary)?);
                Ok(())
            })?;
        }
        if m.has("time")? {
            m.object("time")?;
        }
        let node_types = match (m.has("node_types")?, summary) {
            (false, _) => Vec::new(),
            (true, false) => parse_types(&m, info.nodes)?,
            (true, true) => return Err(m.bad("node_types", "a key of a summary map")),
        };
        Ok(Self {
            name: m.text("name")?,
            description: m.text("description")?,
            attribution: m.text("attribution")?,
            zoom: ZoomRule {
                region_px: zoom.read("region_px", "a number")?,
                open_px: zoom.read("open_px", "a number")?,
                node_px: zoom.read("node_px", "a number")?,
                label_off_px: zoom.read("label_off_px", "a number")?,
            },
            undrawn_nodes,
            source: parse_source(&m.object("source")?, info)?,
            measures,
            levels,
            layers,
            node_types,
        })
    }
}

impl Source {
    fn to_json(&self) -> Value {
        let layout = match &self.layout {
            LayoutKind::NestedDiscs => json!({"kind": "nested-discs"}),
            LayoutKind::Coordinates => json!({"kind": "coordinates"}),
            LayoutKind::Later(later) => later.to_json(),
        };
        let view = self
            .view
            .as_ref()
            .map(|steps| steps.iter().map(Step::to_json).collect::<Vec<_>>());
        let mut o = object(json!({
            "nodes": self.nodes,
            "edges": self.edges,
            "directed": self.directed,
            "view": view,
            "hierarchy": self.hierarchy.to_json(),
            "weight": self.weight.as_ref().map(Weight::to_json),
            "layout": layout,
            "engine": self.engine,
            "seed": self.seed.to_string(),
        }));
        put(&mut o, "graph", self.graph.map(|g| hex(&g)));
        o.into()
    }
}

impl Step {
    fn to_json(&self) -> Value {
        match self {
            Self::Window(w) => json!({"window": {
                "column": w.column,
                "unit": w.unit.map(TimeUnit::name),
                "from": w.from.map(|t| t.to_string()),
                "to": w.to.map(|t| t.to_string()),
            }}),
            Self::Edges(filter) => json!({"edges": filter}),
            Self::Nodes(filter) => json!({"nodes": filter}),
            Self::NodeSet { nodes, digest } => {
                let mut o = object(json!({"nodes": nodes}));
                put(&mut o, "digest", digest.map(|d| hex(&d)));
                json!({"node_set": o})
            }
            Self::Later(later) => later.to_json(),
        }
    }
}

impl Origin {
    fn to_json(&self) -> Value {
        let mut o;
        match self {
            Self::Result {
                operation,
                column,
                key,
            } => {
                o = object(json!({"from": "result", "operation": operation}));
                put(&mut o, "column", column.clone());
                put(&mut o, "key", key.map(|k| hex(&k)));
            }
            Self::Column { name, digest } => {
                o = object(json!({"from": "column", "name": name}));
                put(&mut o, "digest", digest.map(|d| hex(&d)));
            }
            Self::Outside { name, kind, digest } => {
                o = object(json!({"from": "outside", "name": name, "type": kind}));
                put(&mut o, "digest", digest.map(|d| hex(&d)));
            }
            Self::Later(later) => return later.to_json(),
        }
        o.into()
    }
}

impl Weight {
    fn to_json(&self) -> Value {
        match self {
            Self::Pairs => json!({"kind": "pairs"}),
            Self::Events => json!({"kind": "events"}),
            Self::Sum(column) => json!({"kind": "sum", "column": column}),
            Self::Later(later) => later.to_json(),
        }
    }
}

impl Measure {
    fn to_json(&self) -> Value {
        let mut o = match &self.kind {
            MeasureKind::Pairs => object(json!({"kind": "pairs", "type": "uint64"})),
            MeasureKind::Events => object(json!({"kind": "events", "type": "uint64"})),
            MeasureKind::Sum {
                column,
                digest,
                amount,
            } => {
                let (kind, scale) = match amount {
                    Amount::Decimal128(s) => ("decimal128", Some(*s)),
                    Amount::Decimal256(s) => ("decimal256", Some(*s)),
                    Amount::Float64 => ("float64", None),
                };
                let mut o = object(json!({"kind": "sum", "type": kind, "column": column}));
                put(&mut o, "scale", scale);
                put(&mut o, "digest", digest.map(|d| hex(&d)));
                o
            }
            MeasureKind::Later { kind, amount } => object(json!({"kind": kind, "type": amount})),
        };
        o.insert("name".into(), self.name.clone().into());
        if self.kind.element().is_some() {
            for (key, extent) in [
                ("between_regions", &self.between_regions),
                ("between_nodes", &self.between_nodes),
            ] {
                let extent = extent.as_ref().map(|e| e.to_json());
                o.insert(key.into(), extent.unwrap_or_default());
            }
        }
        o.into()
    }
}

impl Extent {
    /// That of `ends`, floats by [`Wide::of_float`] or not; `None` for no amount, or for one
    /// past 32 bytes, which no measure has.
    pub(crate) fn of(ends: Ends, float: bool) -> Option<Box<Self>> {
        let (least, most) = ends.0?;
        let extent = if float {
            Self::Rounded {
                least: least.float(),
                most: most.float(),
            }
        } else {
            Self::Exact {
                least: least.bytes()?,
                most: most.bytes()?,
            }
        };
        Some(Box::new(extent))
    }

    /// The least and the largest, as [`of`](Self::of) takes them.
    pub(super) fn ends(&self) -> (Wide, Wide) {
        match self {
            Self::Exact { least, most } => (Wide::signed(least), Wide::signed(most)),
            Self::Rounded { least, most } => (Wide::of_float(*least), Wide::of_float(*most)),
        }
    }

    fn to_json(self) -> Value {
        match self {
            Self::Exact { least, most } => {
                let text = |v: [u8; 32]| Wide::signed(&v).text();
                json!({"least": text(least), "most": text(most)})
            }
            Self::Rounded { least, most } => json!({"least": least, "most": most}),
        }
    }

    /// The value of `key` in the measure `o`, whose amounts are floats or not.
    fn parse(o: &At<'_>, key: &str, float: bool) -> Result<Option<Box<Self>>, EgmapError> {
        if o.get(key)? == "null" {
            return Ok(None);
        }
        let e = o.object(key)?;
        let (extent, ordered) = if float {
            let end = |key| e.read::<f64>(key, "a number");
            let (least, most) = (end("least")?, end("most")?);
            (Self::Rounded { least, most }, least <= most)
        } else {
            let end = |key| {
                Wide::parse(&e.text(key)?)
                    .ok_or_else(|| e.bad(key, "a decimal string of at most 32 bytes"))
            };
            let (least, most) = (end("least")?, end("most")?);
            let ordered = !Wide::signed(&least).above(Wide::signed(&most));
            (Self::Exact { least, most }, ordered)
        };
        if !ordered {
            return Err(e.bad("least", "at most the largest"));
        }
        Ok(Some(Box::new(extent)))
    }
}

impl Layer {
    fn to_json(&self) -> Value {
        match self {
            Self::Later(kind) => json!({"type": kind}),
            Self::Known(known) => {
                let mut o = object(json!({
                    "title": known.title,
                    "origin": known.origin.to_json(),
                    "type": known.values.name(),
                }));
                put(&mut o, "unit", known.unit.clone());
                put(&mut o, "approximate", known.approximate.then_some(true));
                match &known.values {
                    LayerType::Decimal128(s) | LayerType::Decimal256(s) => {
                        put(&mut o, "scale", Some(*s));
                    }
                    LayerType::Category(kinds) => put(&mut o, "legend", Some(kinds.clone())),
                    _ => {}
                }
                o.into()
            }
        }
    }
}

/// Calls `f` with each value of the JSON object or array `text`, as its text, and with its
/// key, "" in an array; stops at the first error of `f`.
fn each<'a>(
    text: &'a str,
    f: impl FnMut(&str, &'a str) -> Result<(), EgmapError>,
) -> Result<(), EgmapError> {
    struct Each<'e, F> {
        f: F,
        stopped: &'e mut Option<EgmapError>,
    }

    impl<F> Each<'_, F> {
        fn give<'de, E: de::Error>(&mut self, key: &str, value: &'de RawValue) -> Result<(), E>
        where
            F: FnMut(&str, &'de str) -> Result<(), EgmapError>,
        {
            (self.f)(key, value.get()).map_err(|e| {
                *self.stopped = Some(e);
                E::custom("stopped")
            })
        }
    }

    impl<'de, F: FnMut(&str, &'de str) -> Result<(), EgmapError>> Visitor<'de> for Each<'_, F> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON object or array")
        }

        fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
            while let Some(value) = seq.next_element()? {
                self.give("", value)?;
            }
            Ok(())
        }

        fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<(), A::Error> {
            while let Some((key, value)) = map.next_entry::<String, _>()? {
                self.give(&key, value)?;
            }
            Ok(())
        }
    }

    let mut stopped = None;
    let done = serde_json::Deserializer::from_str(text).deserialize_any(Each {
        f,
        stopped: &mut stopped,
    });
    match (stopped, done) {
        (Some(e), _) => Err(e),
        (None, done) => done.map_err(|e| malformed(format!("the metadata: {e}"))),
    }
}

/// An object of the metadata, as its text, and its place, for the message of a refusal.
struct At<'a> {
    place: String,
    text: &'a str,
}

impl<'a> At<'a> {
    fn new(place: &str, text: &'a str) -> Result<Self, EgmapError> {
        if !text.starts_with('{') {
            let place = if place.is_empty() { "it" } else { place };
            return Err(malformed(format!("the metadata: {place} is not an object")));
        }
        Ok(Self {
            place: place.to_owned(),
            text,
        })
    }

    fn path(&self, key: &str) -> String {
        if self.place.is_empty() {
            key.to_owned()
        } else {
            format!("{}.{key}", self.place)
        }
    }

    fn bad(&self, key: &str, want: &str) -> EgmapError {
        malformed(format!("the metadata: {} is not {want}", self.path(key)))
    }

    fn find(&self, key: &str) -> Result<Option<&'a str>, EgmapError> {
        let mut found = None;
        each(self.text, |k, value| {
            if k == key {
                found = Some(value);
            }
            Ok(())
        })?;
        Ok(found)
    }

    fn has(&self, key: &str) -> Result<bool, EgmapError> {
        self.find(key).map(|v| v.is_some())
    }

    fn get(&self, key: &str) -> Result<&'a str, EgmapError> {
        self.find(key)?
            .ok_or_else(|| malformed(format!("the metadata has no {}", self.path(key))))
    }

    /// The value of `key`, of a type that holds no more than its text.
    fn read<T: DeserializeOwned>(&self, key: &str, want: &str) -> Result<T, EgmapError> {
        serde_json::from_str(self.get(key)?).map_err(|_| self.bad(key, want))
    }

    fn object(&self, key: &str) -> Result<Self, EgmapError> {
        Self::new(&self.path(key), self.get(key)?)
    }

    /// What `f` gives of each value of the array `key`, in a list that is first full of
    /// `blank`: one that grows has up to twice its bytes (§ 9).
    fn list<T: Clone>(
        &self,
        key: &str,
        blank: T,
        mut f: impl FnMut(&'a str) -> Result<T, EgmapError>,
    ) -> Result<Vec<T>, EgmapError> {
        let array = self.get(key)?;
        if !array.starts_with('[') {
            return Err(self.bad(key, "an array"));
        }
        let mut count = 0_usize;
        each(array, |_, _| {
            count += 1;
            Ok(())
        })?;
        // Nothing has read the values yet: a `0` takes 2 bytes of the text and would have
        // the place of an element, which takes more. All the elements that the text has
        // room for hold less than this (`bound.rs`).
        if count.saturating_mul(size_of::<T>()) > METADATA {
            return Err(self.bad(key, "an array of such elements: it has too many values"));
        }
        let mut list: Vec<T> = std::iter::repeat_n(blank, count).collect();
        let mut places = list.iter_mut();
        each(array, |_, value| {
            if let Some(place) = places.next() {
                *place = f(value)?;
            }
            Ok(())
        })?;
        Ok(list)
    }

    fn text(&self, key: &str) -> Result<String, EgmapError> {
        self.read(key, "a string")
    }

    fn optional_text(&self, key: &str) -> Result<Option<String>, EgmapError> {
        self.has(key)?.then(|| self.text(key)).transpose()
    }

    fn flag(&self, key: &str) -> Result<bool, EgmapError> {
        self.read(key, "true or false")
    }

    fn count(&self, key: &str) -> Result<u64, EgmapError> {
        self.read(key, "a count")
    }

    /// The object as one of a `name` that this version does not know, of this `kind`.
    fn later(&self, kind: &str, name: &str) -> Later {
        Later {
            what: [kind, " ", name].concat(),
            json: self.text.to_owned(),
        }
    }

    fn scale(&self) -> Result<i8, EgmapError> {
        let want = "an integer from -76 to 76";
        let scale = self.read("scale", want)?;
        if (-76..=76).contains(&scale) {
            Ok(scale)
        } else {
            Err(self.bad("scale", want))
        }
    }

    /// `N` bytes in lowercase hexadecimal.
    fn digits<const N: usize>(&self, key: &str) -> Result<[u8; N], EgmapError> {
        let text = self.text(key)?;
        let mut out = [0; N];
        let digit = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        };
        let pairs = text.as_bytes().chunks(2);
        let whole = text.len() == 2 * N
            && out.iter_mut().zip(pairs).all(|(byte, pair)| {
                let (hi, lo) = (digit(pair[0]), digit(pair[1]));
                hi.zip(lo).is_some_and(|(hi, lo)| {
                    *byte = hi * 16 + lo;
                    true
                })
            });
        if !whole {
            return Err(self.bad(key, "lowercase hexadecimal digits of its length"));
        }
        Ok(out)
    }

    /// The digest that a full map has and a summary map leaves out, whose absence
    /// [`no_fingerprint`](Self::no_fingerprint) checked.
    fn digest(&self, key: &str, summary: bool) -> Result<Option<[u8; 32]>, EgmapError> {
        (!summary).then(|| self.digits(key)).transpose()
    }

    /// Refuses `keys` where the text does not put them.
    fn without(&self, keys: &[&str]) -> Result<(), EgmapError> {
        for key in keys {
            if self.has(key)? {
                return Err(malformed(format!(
                    "the metadata: {} does not go with its type",
                    self.path(key)
                )));
            }
        }
        Ok(())
    }

    /// Refuses the keys that a summary map leaves out (§ 2.2).
    fn no_fingerprint(&self) -> Result<(), EgmapError> {
        // The text was checked before: it is JSON.
        let holds = |text| fingerprint(text).unwrap_or(true);
        let mut found = self.object("source")?.has("graph")?
            || holds(self.get("source")?)
            || holds(self.get("measures")?);
        if self.has("layers")? {
            each(self.object("layers")?.text, |_, layer| {
                found |= holds(layer);
                Ok(())
            })?;
        }
        if found {
            return Err(malformed(
                "the metadata of a summary map holds an identity, a key or a digest",
            ));
        }
        Ok(())
    }
}

/// The `<name>` of a measure or a layer.
fn check_name(name: &str) -> Result<(), EgmapError> {
    let good = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-';
    if (1..=MAX_NAME).contains(&name.len()) && name.bytes().all(good) {
        Ok(())
    } else {
        Err(malformed(format!(
            "the metadata: {name:?} does not name a measure or a layer"
        )))
    }
}

/// An integer from −2^63 to 2^64 − 1 in decimal, with no leading zero.
fn decimal(text: &str) -> Option<i128> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let whole = (1..=20).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    if !whole || (digits.starts_with('0') && text != "0") {
        return None;
    }
    let range = i128::from(i64::MIN)..=i128::from(u64::MAX);
    text.parse().ok().filter(|v| range.contains(v))
}

fn parse_source(s: &At<'_>, info: &MapInfo) -> Result<Source, EgmapError> {
    let summary = info.summary > 0;
    let (nodes, edges) = (s.count("nodes")?, s.count("edges")?);
    let view = if s.get("view")? == "null" {
        None
    } else {
        let chosen = info.nodes..=nodes;
        let steps = s.list("view", Step::Nodes(String::new()), |step| {
            parse_step(step, summary, &chosen)
        })?;
        if steps.is_empty() {
            return Err(s.bad("view", "null or one step or more"));
        }
        Some(steps)
    };
    if nodes < info.nodes || edges < info.edges || (view.is_none() && nodes != info.nodes) {
        return Err(malformed(
            "the metadata: source counts fewer nodes or edges than the map",
        ));
    }
    let layout = s.object("layout")?;
    let hierarchy = parse_origin(&s.object("hierarchy")?, summary)?;
    let weight = if s.get("weight")? == "null" {
        None
    } else {
        Some(parse_weight(&s.object("weight")?)?)
    };
    if weight.is_some() && matches!(hierarchy, Origin::Column { .. } | Origin::Outside { .. }) {
        return Err(s.bad("weight", "null for a grouping that was not computed"));
    }
    Ok(Source {
        graph: s.digest("graph", summary)?,
        nodes,
        edges,
        directed: s.flag("directed")?,
        view,
        hierarchy,
        weight,
        layout: match layout.text("kind")?.as_str() {
            "nested-discs" => LayoutKind::NestedDiscs,
            "coordinates" => LayoutKind::Coordinates,
            kind => LayoutKind::Later(layout.later("kind", kind)),
        },
        engine: s.text("engine")?,
        seed: decimal(&s.text("seed")?).ok_or_else(|| s.bad("seed", "a decimal string"))?,
    })
}

/// A step of a view; a set of nodes has a count in `chosen`.
fn parse_step(text: &str, summary: bool, chosen: &RangeInclusive<u64>) -> Result<Step, EgmapError> {
    let step = At::new("source.view", text)?;
    let (mut key, mut keys) = (String::new(), 0);
    each(text, |k, _| {
        keys += 1;
        k.clone_into(&mut key);
        Ok(())
    })?;
    if keys != 1 {
        return Err(malformed("the metadata: a step of the view has one key"));
    }
    Ok(match key.as_str() {
        "edges" => Step::Edges(step.text(&key)?),
        "nodes" => Step::Nodes(step.text(&key)?),
        "node_set" => {
            let set = step.object(&key)?;
            let nodes = set.count("nodes")?;
            // The steps after it only take nodes away.
            if !chosen.contains(&nodes) {
                return Err(set.bad("nodes", "from the nodes of the map to those of the graph"));
            }
            Step::NodeSet {
                nodes,
                digest: set.digest("digest", summary)?,
            }
        }
        "window" => {
            let w = step.object(&key)?;
            let unit: Option<String> = w.read("unit", "a string or null")?;
            let known = unit.as_deref().map(TimeUnit::parse);
            if known == Some(None) {
                let unit = unit.unwrap_or_default();
                return Ok(Step::Later(step.later("unit", &unit)));
            }
            let end = |key| {
                let text: Option<String> = w.read(key, "a string or null")?;
                text.map(|t| decimal(&t).ok_or_else(|| w.bad(key, "a decimal string")))
                    .transpose()
            };
            let (from, to) = (end("from")?, end("to")?);
            if (from.is_none() && to.is_none()) || from.zip(to).is_some_and(|(a, b)| a > b) {
                return Err(w.bad("from", "an end at or before the other"));
            }
            Step::Window(Box::new(Window {
                column: w.text("column")?,
                unit: known.flatten(),
                from,
                to,
            }))
        }
        _ => Step::Later(step.later("step", &key)),
    })
}

fn parse_origin(o: &At<'_>, summary: bool) -> Result<Origin, EgmapError> {
    let from = o.text("from")?;
    Ok(match from.as_str() {
        "result" => Origin::Result {
            operation: o.text("operation")?,
            column: o.optional_text("column")?,
            key: o.has("key")?.then(|| o.digits("key")).transpose()?,
        },
        "column" => Origin::Column {
            name: o.text("name")?,
            digest: o.digest("digest", summary)?,
        },
        "outside" => {
            let kind = o.text("type")?;
            if !is_column_type(&kind) {
                return Ok(Origin::Later(o.later("outside values of type", &kind)));
            }
            Origin::Outside {
                name: o.text("name")?,
                kind,
                digest: o.digest("digest", summary)?,
            }
        }
        _ => Origin::Later(o.later("origin", &from)),
    })
}

fn parse_weight(w: &At<'_>) -> Result<Weight, EgmapError> {
    let kind = w.text("kind")?;
    if kind == "sum" {
        return Ok(Weight::Sum(w.text("column")?));
    }
    w.without(&["column"])?;
    Ok(match kind.as_str() {
        "pairs" => Weight::Pairs,
        "events" => Weight::Events,
        _ => Weight::Later(w.later("kind", &kind)),
    })
}

/// Whether `text` is a type of `eg-columns.md` § 2, as the `type` of outside values
/// writes it.
fn is_column_type(text: &str) -> bool {
    let within = |name: &str, close: &str| {
        text.strip_prefix(name)
            .and_then(|rest| rest.strip_suffix(close))
    };
    let of = |digits: &str, range: RangeInclusive<i128>| {
        decimal(digits).is_some_and(|v| range.contains(&v))
    };
    let is_decimal = |name: &str, most: i128| {
        within(name, ")")
            .and_then(|r| r.split_once(", "))
            .is_some_and(|(p, s)| of(p, 1..=most) && of(s, -76..=76))
    };
    matches!(
        text,
        "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "float32"
            | "float64"
            | "bool"
            | "dictionary"
    ) || within("timestamp[", "]").is_some_and(|u| TimeUnit::parse(u).is_some())
        || within("fixed_size_binary[", "]").is_some_and(|w| of(w, 1..=1 << 20))
        || is_decimal("decimal128(", 38)
        || is_decimal("decimal256(", 76)
}

fn parse_measures(m: &At<'_>, summary: bool) -> Result<Vec<Measure>, EgmapError> {
    let (mut names, mut counted) = (BTreeSet::new(), BTreeSet::new());
    let mut pairs = 0;
    let blank = Measure {
        name: String::new(),
        kind: MeasureKind::Pairs,
        between_regions: None,
        between_nodes: None,
    };
    let measures = m.list("measures", blank, |text| {
        let o = At::new("measures", text)?;
        let (name, kind, amount) = (o.text("name")?, o.text("kind")?, o.text("type")?);
        check_name(&name)?;
        pairs += u32::from(kind == "pairs");
        let known = ["pairs", "events", "sum"].contains(&kind.as_str())
            && ["uint64", "decimal128", "decimal256", "float64"].contains(&amount.as_str());
        let kind = match (kind.as_str(), amount.as_str()) {
            _ if !known => MeasureKind::Later { kind, amount },
            ("pairs", "uint64") => MeasureKind::Pairs,
            ("events", "uint64") => MeasureKind::Events,
            ("sum", "decimal128" | "decimal256" | "float64") => MeasureKind::Sum {
                column: o.text("column")?,
                digest: o.digest("digest", summary)?,
                amount: match amount.as_str() {
                    "decimal128" => Amount::Decimal128(o.scale()?),
                    "decimal256" => Amount::Decimal256(o.scale()?),
                    _ => Amount::Float64,
                },
            },
            _ => return Err(o.bad("type", "a type of its kind")),
        };
        match &kind {
            MeasureKind::Pairs | MeasureKind::Events => {
                o.without(&["scale", "column", "digest"])?;
            }
            MeasureKind::Sum {
                amount: Amount::Float64,
                ..
            } => o.without(&["scale"])?,
            _ => {}
        }
        // No two known measures count the same: `pairs` is counted below.
        let same = match &kind {
            MeasureKind::Events => Some(None),
            MeasureKind::Sum { column, .. } => Some(Some(column.clone())),
            _ => None,
        };
        if !names.insert(name.clone()) || same.is_some_and(|s| !counted.insert(s)) {
            return Err(malformed(format!(
                "the metadata: measure {name} is there twice"
            )));
        }
        let of = |key| match kind.element() {
            Some(element) => Extent::parse(&o, key, element == Element::F64),
            None => Ok(None),
        };
        let (between_regions, between_nodes) = (of("between_regions")?, of("between_nodes")?);
        if summary && between_nodes.is_some() {
            return Err(o.bad("between_nodes", "null in a summary map"));
        }
        Ok(Measure {
            name,
            kind,
            between_regions,
            between_nodes,
        })
    })?;
    if pairs != 1 {
        return Err(malformed(
            "the metadata: a map has one measure of kind pairs",
        ));
    }
    Ok(measures)
}

fn parse_layer(l: &At<'_>, summary: bool) -> Result<Layer, EgmapError> {
    let kind = l.text("type")?;
    let values = match kind.as_str() {
        "uint8" => LayerType::Uint8,
        "uint16" => LayerType::Uint16,
        "uint32" => LayerType::Uint32,
        "uint64" => LayerType::Uint64,
        "int32" => LayerType::Int32,
        "int64" => LayerType::Int64,
        "float32" => LayerType::Float32,
        "float64" => LayerType::Float64,
        "decimal128" => LayerType::Decimal128(l.scale()?),
        "decimal256" => LayerType::Decimal256(l.scale()?),
        "category" => LayerType::Category(parse_kinds(l)?),
        _ => return Ok(Layer::Later(kind)),
    };
    if !matches!(values, LayerType::Decimal128(_) | LayerType::Decimal256(_)) {
        l.without(&["scale"])?;
    }
    if !matches!(values, LayerType::Category(_)) {
        l.without(&["legend"])?;
    }
    Ok(Layer::Known(Box::new(KnownLayer {
        title: l.text("title")?,
        origin: parse_origin(&l.object("origin")?, summary)?,
        values,
        unit: l.optional_text("unit")?,
        approximate: l.has("approximate")? && l.flag("approximate")?,
    })))
}

fn parse_kinds(l: &At<'_>) -> Result<Vec<String>, EgmapError> {
    let bad = || {
        l.bad(
            "legend",
            "at most 256 different texts of at most 1,024 bytes",
        )
    };
    let kinds: Vec<String> = l.list("legend", String::new(), |text| {
        serde_json::from_str(text).map_err(|_| bad())
    })?;
    let twice = |i: usize| kinds[..i].contains(&kinds[i]);
    if kinds.len() > MAX_BINS
        || kinds.iter().any(|k| k.len() > MAX_TEXT)
        || (0..kinds.len()).any(twice)
    {
        return Err(bad());
    }
    Ok(kinds)
}

/// The types of the nodes, whose counts add up to the `nodes` of the map.
fn parse_types(m: &At<'_>, nodes: u64) -> Result<Vec<NodeType>, EgmapError> {
    let blank = NodeType {
        name: String::new(),
        nodes: 0,
    };
    let types = m.list("node_types", blank, |text| {
        let of = At::new("node_types", text)?;
        Ok(NodeType {
            name: of.text("name")?,
            nodes: of.count("nodes")?,
        })
    })?;
    if types.is_empty() {
        return Err(m.bad("node_types", "one type or more"));
    }
    check_types(&types, nodes).map_err(|what| m.bad("node_types", what))?;
    Ok(types)
}

/// Checks that `types` can be the types of the nodes of a map of `nodes` nodes: else, what they
/// have to be.
pub(crate) fn check_types(types: &[NodeType], nodes: u64) -> Result<(), &'static str> {
    let (mut names, mut left) = (BTreeSet::new(), Some(nodes));
    for NodeType { name, nodes } in types {
        let apart = |c: char| c.is_control() || c == ':' || c == ',';
        if !(1..=MAX_TYPE).contains(&name.len()) || name.contains(apart) {
            return Err("names of types of nodes");
        }
        if !names.insert(name) {
            return Err("types with a name each");
        }
        left = left.and_then(|left| left.checked_sub(*nodes));
    }
    match left {
        Some(0) => Ok(()),
        _ => Err("types that have the nodes of the map"),
    }
}

/// Checks the rules of § 2.2 on `text` that a JSON parser does not have: no key twice in an
/// object, none that is [`RESERVED`], and at most [`MAX_DEPTH`] objects and arrays in one
/// another. Gives whether an object in it has a `key` or a `digest`, which a summary map
/// leaves out.
fn fingerprint(text: &str) -> Result<bool, serde_json::Error> {
    let mut parser = serde_json::Deserializer::from_str(text);
    let found = Strict { room: MAX_DEPTH }.deserialize(&mut parser)?;
    parser.end()?;
    Ok(found)
}

/// Reads a value whose objects and arrays nest at most `room` deep.
#[derive(Clone, Copy)]
struct Strict {
    room: u32,
}

impl Strict {
    fn inner<E: de::Error>(self) -> Result<Self, E> {
        let room = self
            .room
            .checked_sub(1)
            .ok_or_else(|| E::custom("nested more than 64 deep"))?;
        Ok(Self { room })
    }
}

impl<'de> DeserializeSeed<'de> for Strict {
    type Value = bool;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<bool, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict {
    type Value = bool;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_bool<E>(self, _: bool) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_u64<E>(self, _: u64) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_i64<E>(self, _: i64) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_f64<E>(self, _: f64) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_str<E>(self, _: &str) -> Result<bool, E> {
        Ok(false)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
        let inner = self.inner()?;
        let mut found = false;
        while let Some(within) = seq.next_element_seed(inner)? {
            found |= within;
        }
        Ok(found)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
        let inner = self.inner()?;
        let mut found = false;
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if key.starts_with(RESERVED) {
                return Err(de::Error::custom(format!("the key {key:?} is reserved")));
            }
            found |= key == "key" || key == "digest";
            found |= map.next_value_seed(inner)?;
            if let Some(key) = keys.replace(key) {
                return Err(de::Error::custom(format!("the key {key:?} twice")));
            }
        }
        Ok(found)
    }
}
