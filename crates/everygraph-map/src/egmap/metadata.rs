// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The metadata (§ 2.2, § 5.3, § 5.6): what the map says of its data. The writer writes
//! the types of this module as JSON; [`Metadata::parse`] reads them back and is the one
//! check of the text, for the writer and for every reader that opens a map.
//!
//! A name that this version does not know is kept as the JSON object that holds it
//! (`Later`), and [`Metadata::unknown`] names it for the user.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use everygraph_core::hex;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};

use super::write::MapInfo;
use super::{EgmapError, Element, malformed};

/// A JSON object.
pub type Object = serde_json::Map<String, Value>;

const FORMAT: &str = "everygraph-egmap";
/// The deepest that objects and arrays nest (§ 2.2).
const MAX_DEPTH: u32 = 64;
/// The most characters of the `<name>` of a measure or a layer.
const MAX_NAME: usize = 12;
/// The most bytes of a kind in the legend of a category, and of a region's name.
pub(super) const MAX_TEXT: usize = 1024;
/// The most kinds of a category and bins of a layer of numbers.
pub(super) const MAX_BINS: usize = 256;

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
    /// What the map was made from.
    pub source: Source,
    /// What the map counts, the main measure first (§ 5.3).
    pub measures: Vec<Measure>,
    /// The levels of the map tree, from the top.
    pub levels: Vec<Level>,
    /// The layers by the `<name>` of their arrays (§ 5.6).
    pub layers: BTreeMap<String, Layer>,
    /// The definition of the time buckets, whose keys 1.0 does not define (§ 5.6).
    pub time: Option<Object>,
}

/// The pixel thresholds of the zoom rule (§ 3.1) the builder chose.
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
    /// How the discs are placed.
    pub layout: Layout,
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
    Window {
        /// The time column's name.
        column: String,
        /// The unit of the ends; `None` for a column of integers of its own.
        unit: Option<TimeUnit>,
        /// The first time in the window; `None` for an open end.
        from: Option<i128>,
        /// The last time in the window; `None` for an open end.
        to: Option<i128>,
    },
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
    Later(Object),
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
    Later(Object),
}

/// How the discs are placed (§ 3.5).
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// The rule of the places.
    pub kind: LayoutKind,
    /// The other keys of the object: the layout's parameters.
    pub parameters: Object,
}

/// The rule of a layout (§ 3.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    /// Each disc inside its parent's (ADR 0017).
    NestedDiscs,
    /// Each node at coordinates that the user gave.
    Coordinates,
    /// A kind that this version does not know.
    Later(String),
}

/// What the map counts (§ 5.3).
#[derive(Clone, Debug, PartialEq)]
pub struct Measure {
    /// The `<name>` of its arrays.
    pub name: String,
    /// What an amount is.
    pub kind: MeasureKind,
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
    Later(Object),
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
            Self::Later(_) => None,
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
    /// Whether the partition is weak.
    pub weak: bool,
}

/// A layer: one value per node (§ 5.6).
#[derive(Clone, Debug, PartialEq)]
pub enum Layer {
    /// A layer of a type that this version knows.
    Known {
        /// The name a reader shows.
        title: String,
        /// Where the values come from.
        origin: Origin,
        /// Their type.
        values: LayerType,
        /// Their unit.
        unit: Option<String>,
    },
    /// A layer of a type that this version does not know: it is left out.
    Later(Object),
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
        match self.element() {
            Element::F32 | Element::F64 => Element::F64,
            Element::I128 | Element::I256 => Element::I256,
            _ => Element::I128,
        }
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

impl Metadata {
    /// The JSON object of § 2.2.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let z = &self.zoom;
        let levels: Vec<Value> = self
            .levels
            .iter()
            .map(|l| json!({"modularity": l.modularity, "baseline": l.baseline, "weak": l.weak}))
            .collect();
        let mut o = object(json!({
            "format": FORMAT,
            "version": "1.0",
            "name": self.name,
            "description": self.description,
            "attribution": self.attribution,
            "zoom": {
                "region_px": z.region_px,
                "open_px": z.open_px,
                "node_px": z.node_px,
                "label_off_px": z.label_off_px,
            },
            "source": self.source.to_json(),
            "measures": self.measures.iter().map(Measure::to_json).collect::<Vec<_>>(),
            "levels": levels,
        }));
        if !self.layers.is_empty() {
            let layers: Object = self
                .layers
                .iter()
                .map(|(name, l)| (name.clone(), l.to_json()))
                .collect();
            o.insert("layers".into(), layers.into());
        }
        put(&mut o, "time", self.time.clone());
        o.into()
    }

    /// The names that this version does not know, for the user (§ 2.2): each what it is
    /// and its name, in the order of the text.
    #[must_use]
    pub fn unknown(&self) -> Vec<String> {
        let mut names = Vec::new();
        let word = |o: &Object, key: &str| {
            o.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let origin = |what: &str, origin: &Origin, names: &mut Vec<String>| {
            if let Origin::Later(o) = origin {
                let from = word(o, "from");
                names.push(if from == "outside" {
                    format!("{what}: outside values of type {}", word(o, "type"))
                } else {
                    format!("{what}: origin {from}")
                });
            }
        };
        for step in self.source.view.iter().flatten() {
            if let Step::Later(o) = step {
                let unit = o.get("window").and_then(Value::as_object);
                names.push(match unit {
                    Some(w) => format!("view: unit {}", word(w, "unit")),
                    None => format!("view: step {}", o.keys().next().map_or("", |k| k)),
                });
            }
        }
        origin("hierarchy", &self.source.hierarchy, &mut names);
        if let LayoutKind::Later(kind) = &self.source.layout.kind {
            names.push(format!("layout: kind {kind}"));
        }
        for m in &self.measures {
            if let MeasureKind::Later(o) = &m.kind {
                names.push(format!(
                    "measure {}: kind {}, type {}",
                    m.name,
                    word(o, "kind"),
                    word(o, "type")
                ));
            }
        }
        for (name, layer) in &self.layers {
            match layer {
                Layer::Later(o) => names.push(format!("layer {name}: type {}", word(o, "type"))),
                Layer::Known { origin: from, .. } => {
                    origin(&format!("layer {name}"), from, &mut names);
                }
            }
        }
        names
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
        let value = strict_json(text)
            .map_err(|e| malformed(format!("the metadata is not the JSON of § 2.2: {e}")))?;
        let m = At::new("", &value)?;
        if m.text("format")? != FORMAT {
            return Err(m.bad("format", "\"everygraph-egmap\""));
        }
        let minor = m.text("version")?.strip_prefix("1.");
        if !minor.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            return Err(m.bad("version", "\"1.<n>\""));
        }
        let summary = info.summary > 0;
        if summary {
            m.no_fingerprint()?;
        }
        let zoom = m.object("zoom")?;
        let measures = parse_measures(&m, summary)?;
        let levels = m.array("levels")?.iter().map(|l| {
            let l = At::new("levels", l)?;
            let number = |key| match l.get(key)? {
                Value::Null => Ok(None),
                _ => l.number(key).map(Some),
            };
            Ok(Level {
                modularity: number("modularity")?,
                baseline: number("baseline")?,
                weak: l.flag("weak")?,
            })
        });
        let mut layers = BTreeMap::new();
        if m.has("layers") {
            let all = m.object("layers")?;
            for name in all.map.keys() {
                check_name(name)?;
                let layer = parse_layer(&all.object(name)?, summary)?;
                layers.insert(name.clone(), layer);
            }
        }
        Ok(Self {
            name: m.text("name")?.to_owned(),
            description: m.text("description")?.to_owned(),
            attribution: m.text("attribution")?.to_owned(),
            zoom: ZoomRule {
                region_px: zoom.number("region_px")?,
                open_px: zoom.number("open_px")?,
                node_px: zoom.number("node_px")?,
                label_off_px: zoom.number("label_off_px")?,
            },
            source: parse_source(&m.object("source")?, info)?,
            measures,
            levels: levels.collect::<Result<_, EgmapError>>()?,
            layers,
            time: m
                .has("time")
                .then(|| m.object("time").map(|t| t.map.clone()))
                .transpose()?,
        })
    }
}

impl Source {
    fn to_json(&self) -> Value {
        let mut layout = self.layout.parameters.clone();
        let kind = match &self.layout.kind {
            LayoutKind::NestedDiscs => "nested-discs",
            LayoutKind::Coordinates => "coordinates",
            LayoutKind::Later(kind) => kind,
        };
        layout.insert("kind".into(), kind.into());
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
            Self::Window {
                column,
                unit,
                from,
                to,
            } => json!({"window": {
                "column": column,
                "unit": unit.map(TimeUnit::name),
                "from": from.map(|t| t.to_string()),
                "to": to.map(|t| t.to_string()),
            }}),
            Self::Edges(filter) => json!({"edges": filter}),
            Self::Nodes(filter) => json!({"nodes": filter}),
            Self::NodeSet { nodes, digest } => {
                let mut o = object(json!({"nodes": nodes}));
                put(&mut o, "digest", digest.map(|d| hex(&d)));
                json!({"node_set": o})
            }
            Self::Later(o) => o.clone().into(),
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
            Self::Later(later) => o = later.clone(),
        }
        o.into()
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
            MeasureKind::Later(later) => later.clone(),
        };
        o.insert("name".into(), self.name.clone().into());
        o.into()
    }
}

impl Layer {
    fn to_json(&self) -> Value {
        match self {
            Self::Later(o) => o.clone().into(),
            Self::Known {
                title,
                origin,
                values,
                unit,
            } => {
                let mut o = object(json!({
                    "title": title,
                    "origin": origin.to_json(),
                    "type": values.name(),
                }));
                put(&mut o, "unit", unit.clone());
                match values {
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

/// An object of the metadata and its place in it, for the message of a refusal.
struct At<'a> {
    place: String,
    map: &'a Object,
}

impl<'a> At<'a> {
    fn new(place: &str, value: &'a Value) -> Result<Self, EgmapError> {
        value
            .as_object()
            .map(|map| Self {
                place: place.to_owned(),
                map,
            })
            .ok_or_else(|| malformed(format!("the metadata: {place} is not an object")))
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

    fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    fn get(&self, key: &str) -> Result<&'a Value, EgmapError> {
        self.map
            .get(key)
            .ok_or_else(|| malformed(format!("the metadata has no {}", self.path(key))))
    }

    fn object(&self, key: &str) -> Result<Self, EgmapError> {
        Self::new(&self.path(key), self.get(key)?)
    }

    fn array(&self, key: &str) -> Result<&'a Vec<Value>, EgmapError> {
        let v = self.get(key)?;
        v.as_array().ok_or_else(|| self.bad(key, "an array"))
    }

    fn text(&self, key: &str) -> Result<&'a str, EgmapError> {
        let v = self.get(key)?;
        v.as_str().ok_or_else(|| self.bad(key, "a string"))
    }

    fn owned(&self, key: &str) -> Result<String, EgmapError> {
        self.text(key).map(str::to_owned)
    }

    fn optional_text(&self, key: &str) -> Result<Option<String>, EgmapError> {
        self.has(key).then(|| self.owned(key)).transpose()
    }

    fn flag(&self, key: &str) -> Result<bool, EgmapError> {
        let v = self.get(key)?;
        v.as_bool().ok_or_else(|| self.bad(key, "true or false"))
    }

    fn number(&self, key: &str) -> Result<f64, EgmapError> {
        let v = self.get(key)?;
        v.as_f64().ok_or_else(|| self.bad(key, "a number"))
    }

    fn count(&self, key: &str) -> Result<u64, EgmapError> {
        let v = self.get(key)?;
        v.as_u64().ok_or_else(|| self.bad(key, "a count"))
    }

    fn scale(&self) -> Result<i8, EgmapError> {
        let v = self.get("scale")?;
        v.as_i64()
            .and_then(|s| i8::try_from(s).ok())
            .filter(|s| (-76..=76).contains(s))
            .ok_or_else(|| self.bad("scale", "an integer from -76 to 76"))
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
                    *byte = hi << 4 | lo;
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
        match keys.iter().find(|k| self.has(k)) {
            Some(k) => Err(malformed(format!(
                "the metadata: {} does not go with its type",
                self.path(k)
            ))),
            None => Ok(()),
        }
    }

    /// Refuses the keys that a summary map leaves out (§ 2.2).
    fn no_fingerprint(&self) -> Result<(), EgmapError> {
        fn holds(v: &Value) -> bool {
            match v {
                Value::Object(o) => o
                    .iter()
                    .any(|(k, v)| k == "key" || k == "digest" || holds(v)),
                Value::Array(a) => a.iter().any(holds),
                _ => false,
            }
        }
        let source = self.object("source")?;
        let layers = self.map.get("layers").and_then(Value::as_object);
        if source.has("graph")
            || holds(self.get("source")?)
            || holds(self.get("measures")?)
            || layers.is_some_and(|l| l.values().any(holds))
        {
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
    let view = match s.get("view")? {
        Value::Null => None,
        _ => {
            let steps = s.array("view")?;
            if steps.is_empty() {
                return Err(s.bad("view", "null or one step or more"));
            }
            let steps = steps.iter().map(|v| parse_step(v, summary));
            Some(steps.collect::<Result<_, _>>()?)
        }
    };
    if nodes < info.nodes || edges < info.edges || (view.is_none() && nodes != info.nodes) {
        return Err(malformed(
            "the metadata: source counts fewer nodes or edges than the map",
        ));
    }
    let layout = s.object("layout")?;
    let mut parameters = layout.map.clone();
    parameters.remove("kind");
    Ok(Source {
        graph: s.digest("graph", summary)?,
        nodes,
        edges,
        directed: s.flag("directed")?,
        view,
        hierarchy: parse_origin(&s.object("hierarchy")?, summary)?,
        layout: Layout {
            kind: match layout.text("kind")? {
                "nested-discs" => LayoutKind::NestedDiscs,
                "coordinates" => LayoutKind::Coordinates,
                kind => LayoutKind::Later(kind.to_owned()),
            },
            parameters,
        },
        engine: s.owned("engine")?,
        seed: decimal(s.text("seed")?).ok_or_else(|| s.bad("seed", "a decimal string"))?,
    })
}

fn parse_step(value: &Value, summary: bool) -> Result<Step, EgmapError> {
    let step = At::new("source.view", value)?;
    let mut keys = step.map.keys();
    let (Some(key), None) = (keys.next(), keys.next()) else {
        return Err(malformed("the metadata: a step of the view has one key"));
    };
    Ok(match key.as_str() {
        "edges" => Step::Edges(step.owned(key)?),
        "nodes" => Step::Nodes(step.owned(key)?),
        "node_set" => {
            let set = step.object(key)?;
            Step::NodeSet {
                nodes: set.count("nodes")?,
                digest: set.digest("digest", summary)?,
            }
        }
        "window" => {
            let w = step.object(key)?;
            let unit = match w.get("unit")? {
                Value::Null => None,
                _ => match TimeUnit::parse(w.text("unit")?) {
                    Some(unit) => Some(unit),
                    None => return Ok(Step::Later(step.map.clone())),
                },
            };
            let end = |key| match w.get(key)? {
                Value::Null => Ok(None),
                _ => decimal(w.text(key)?)
                    .map(Some)
                    .ok_or_else(|| w.bad(key, "a decimal string")),
            };
            let (from, to) = (end("from")?, end("to")?);
            if (from.is_none() && to.is_none()) || from.zip(to).is_some_and(|(a, b)| a > b) {
                return Err(w.bad("from", "an end at or before the other"));
            }
            Step::Window {
                column: w.owned("column")?,
                unit,
                from,
                to,
            }
        }
        _ => Step::Later(step.map.clone()),
    })
}

fn parse_origin(o: &At<'_>, summary: bool) -> Result<Origin, EgmapError> {
    Ok(match o.text("from")? {
        "result" => Origin::Result {
            operation: o.owned("operation")?,
            column: o.optional_text("column")?,
            key: o.has("key").then(|| o.digits("key")).transpose()?,
        },
        "column" => Origin::Column {
            name: o.owned("name")?,
            digest: o.digest("digest", summary)?,
        },
        "outside" if is_column_type(o.text("type")?) => Origin::Outside {
            name: o.owned("name")?,
            kind: o.owned("type")?,
            digest: o.digest("digest", summary)?,
        },
        _ => Origin::Later(o.map.clone()),
    })
}

/// Whether `text` is a type of `eg-columns.md` § 2, as the `type` of outside values
/// writes it.
fn is_column_type(text: &str) -> bool {
    let within = |name: &str, close: &str| {
        text.strip_prefix(name)
            .and_then(|rest| rest.strip_suffix(close))
    };
    let of = |digits: &str, range: std::ops::RangeInclusive<i128>| {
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
    let mut measures: Vec<Measure> = Vec::new();
    let (mut names, mut counted) = (BTreeSet::new(), BTreeSet::new());
    let mut pairs = 0;
    for value in m.array("measures")? {
        let o = At::new("measures", value)?;
        let (name, kind, amount) = (o.owned("name")?, o.text("kind")?, o.text("type")?);
        check_name(&name)?;
        pairs += u32::from(kind == "pairs");
        let known = ["pairs", "events", "sum"].contains(&kind)
            && ["uint64", "decimal128", "decimal256", "float64"].contains(&amount);
        let kind = match (kind, amount) {
            _ if !known => {
                let mut later = o.map.clone();
                later.remove("name");
                MeasureKind::Later(later)
            }
            ("pairs", "uint64") => MeasureKind::Pairs,
            ("events", "uint64") => MeasureKind::Events,
            ("sum", "decimal128" | "decimal256" | "float64") => MeasureKind::Sum {
                column: o.owned("column")?,
                digest: o.digest("digest", summary)?,
                amount: match amount {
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
        measures.push(Measure { name, kind });
    }
    if pairs != 1 {
        return Err(malformed(
            "the metadata: a map has one measure of kind pairs",
        ));
    }
    Ok(measures)
}

fn parse_layer(l: &At<'_>, summary: bool) -> Result<Layer, EgmapError> {
    let values = match l.text("type")? {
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
        _ => return Ok(Layer::Later(l.map.clone())),
    };
    if !matches!(values, LayerType::Decimal128(_) | LayerType::Decimal256(_)) {
        l.without(&["scale"])?;
    }
    if !matches!(values, LayerType::Category(_)) {
        l.without(&["legend"])?;
    }
    Ok(Layer::Known {
        title: l.owned("title")?,
        origin: parse_origin(&l.object("origin")?, summary)?,
        values,
        unit: l.optional_text("unit")?,
    })
}

fn parse_kinds(l: &At<'_>) -> Result<Vec<String>, EgmapError> {
    let bad = || {
        l.bad(
            "legend",
            "at most 256 different texts of at most 1,024 bytes",
        )
    };
    let values = l.array("legend")?;
    if values.len() > MAX_BINS {
        return Err(bad());
    }
    let mut seen = BTreeSet::new();
    values
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|t| t.len() <= MAX_TEXT && seen.insert(*t))
                .map(str::to_owned)
                .ok_or_else(bad)
        })
        .collect()
}

/// `text` as JSON, with the rules of § 2.2 that a JSON parser does not have: no key twice
/// in an object, and at most [`MAX_DEPTH`] objects and arrays in one another.
fn strict_json(text: &str) -> Result<Value, serde_json::Error> {
    let mut parser = serde_json::Deserializer::from_str(text);
    let value = Strict { room: MAX_DEPTH }.deserialize(&mut parser)?;
    parser.end()?;
    Ok(value)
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
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let inner = self.inner()?;
        let mut out = Vec::new();
        while let Some(v) = seq.next_element_seed(inner)? {
            out.push(v);
        }
        Ok(out.into())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let inner = self.inner()?;
        let mut out = Object::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = map.next_value_seed(inner)?;
            if out.contains_key(&key) {
                return Err(de::Error::custom(format!("the key {key:?} twice")));
            }
            out.insert(key, value);
        }
        Ok(out.into())
    }
}
