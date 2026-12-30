// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The builder of a map file (ADR 0018, `docs/spec/egmap.md`): from a graph file with its map
//! tree, the layout of that tree and its measures, all stored, to a map.
//!
//! The stages, each a function from what the ones before it made:
//!
//! 1. `names`: the names of the nodes in their order, through the scratch space where they do not
//!    fit the memory.
//! 2. `frame`: the region table and the map order, from the tree.
//! 3. `layers`: the values of each layer, with the statistics of every region.
//! 4. `links`: the lists of the graph in map order, from one pass over them (two for a directed
//!    graph), through a scratch space where they do not fit the memory; and `outer`: what joins
//!    each region to those around it, from the same records.
//! 5. `regions`: the matrix, the partners and the measures, from the tree's sibling graph and
//!    the stored measures; then the main members.
//! 6. `frame`: the discs and the places on the map, from the layout.
//! 7. `shown` and `labels`: from which zoom each thing is drawn, and has its name; `given` has the
//!    names of regions that come from a column.
//! 8. `tiles`: the tiles, zoom after zoom.
//!
//! [`Plan`] counts the memory, the scratch space and the passes before anything is held. The
//! bytes of the map do not depend on it, nor on the threads.

mod amounts;
mod column;
mod frame;
mod given;
mod labels;
mod layers;
mod links;
mod names;
mod outer;
mod plan;
mod regions;
mod runs;
mod shown;
mod text;
mod tiles;

use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64};

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::StoredMap;
use everygraph_community::map::measure::Counted;
use everygraph_community::map::summary::Kept;
use everygraph_core::{ByteSink, ByteSource, Memory, MemoryError, MemoryKind, NodeArray, widen};
use everygraph_format::adjacency::AdjacencyIndex;
use everygraph_format::container::{Container, ContainerError, ResultKey};
use everygraph_kernels::edge_map::{self, Compressed};

use crate::array::{array, whole};
use crate::egmap;
use crate::egmap::members::{MOST, NONE};
use crate::egmap::{
    EgmapError, Ends, Extent, KnownLayer, LayoutKind, Level, MapInfo, MapWriter, Measure, Metadata,
    NodeType, Origin, Source, Values, Weight,
};
use crate::layout::{self, StoredLayout};
use amounts::Amounts;
use frame::Regions;
use given::Given;
use labels::Content;
use layers::Layers;
pub use layers::{Layer, LayerFrom};
use links::{Degrees, Lists, Rows, chunk};
use outer::Outer;
pub use plan::{Plan, Stage};
use regions::StoredMeasure;
use runs::Scratch;
use shown::{RULE, Shown};
use tiles::Tiles;

/// Gives the name of a node: appends it to the text.
pub type Name<'a> = dyn Fn(u32, &mut String) -> Result<(), BuildError> + Sync + 'a;

/// Whether the build has to stop. It is asked often, and from any thread.
pub type Stop<'a> = dyn Fn() -> bool + Sync + 'a;

/// What a map is made from, and what it says of itself.
pub struct Request<'a, S> {
    /// The graph file, in memory or mapped where it has a column to add up.
    pub file: &'a Container<S>,
    /// The index of its `adjacency.out`.
    pub lists: &'a AdjacencyIndex,
    /// The key of the map tree. Its layout ([`layout::key`]) and its measures
    /// ([`everygraph_community::map::measure::key`]) are stored too.
    pub tree: &'a ResultKey,
    /// What the map counts, the main measure first. The pairs are always counted, and the
    /// events where a pair repeats.
    pub counted: &'a [Counted],
    /// What a pair counted in the communities of the tree. The metadata names it, whether or not
    /// the map counts it too.
    pub weight: &'a Counted,
    /// What the map can be coloured by, in the order that a reader shows.
    pub layers: &'a [Layer<'a>],
    /// The categories by which the regions have their names, stored for the tree
    /// ([`everygraph_community::map::summary`]); without them each has that of its main node.
    pub label: Option<&'a Kept<'a>>,
    /// Whether `file` is a graph file that stays. The metadata then gives the keys of the results
    /// that the map is made from; the graph of a map without them was in memory only.
    pub stored: bool,
    /// The names of the nodes.
    pub names: &'a Name<'a>,
    /// The types of the nodes in the order of their ids: together they have all nodes. Empty for a
    /// graph that has none.
    pub types: &'a [NodeType],
    /// Whether a reader of the map finds a node by its name ([`Plan::search`] is what it takes).
    pub search: bool,
    /// The graph's name.
    pub name: &'a str,
    /// One line on what the map shows.
    pub description: &'a str,
    /// Where the graph comes from.
    pub attribution: &'a str,
    /// The engine's version.
    pub engine: &'a str,
    /// The seed of the communities.
    pub seed: u64,
    /// Whether to stop.
    pub stop: &'a Stop<'a>,
}

impl<S: ByteSource> fmt::Debug for Request<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Request");
        d.field("tree", self.tree).field("counted", &self.counted);
        d.finish_non_exhaustive()
    }
}

/// What the request asks for and the map has not, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    /// What it is.
    pub what: Asked,
    /// Why the map has not it.
    pub why: &'static str,
}

/// A part of a map that a request asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The measure that counts this.
    Measure(Counted),
    /// The layer of this place in [`Request::layers`].
    Layer(usize),
    /// The types of the nodes.
    Types,
}

/// Why a stored measure, or what a stage adds up, is not in the map.
const NOT_STORED: &str = "it is not stored for this map tree";
const PAST: &str = "a sum of it is past its type";

/// The place, among those of the plan that are left, of a measure or a layer with a sum that is
/// past its type.
enum Past {
    Measure(usize),
    Layer(usize),
}

/// Why a map could not be built.
#[derive(Debug)]
#[non_exhaustive]
pub enum BuildError {
    /// The memory budget refused it: before anything was held when it is too small.
    Memory(MemoryError),
    /// The graph file, or what is stored in it.
    Graph(HierarchyError),
    /// The map file, or the scratch space.
    Map(EgmapError),
    /// The request asked to stop.
    Stopped,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(e) => e.fmt(f),
            Self::Graph(e) => e.fmt(f),
            Self::Map(e) => e.fmt(f),
            Self::Stopped => f.write_str("stopped"),
        }
    }
}

impl Error for BuildError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::Memory(e) => e,
            Self::Graph(e) => e,
            Self::Map(e) => e,
            Self::Stopped => return None,
        })
    }
}

impl From<MemoryError> for BuildError {
    fn from(e: MemoryError) -> Self {
        Self::Memory(e)
    }
}

impl From<HierarchyError> for BuildError {
    fn from(e: HierarchyError) -> Self {
        match e {
            HierarchyError::Graph(edge_map::Error::Memory(e)) => Self::Memory(e),
            e => Self::Graph(e),
        }
    }
}

impl From<edge_map::Error> for BuildError {
    fn from(e: edge_map::Error) -> Self {
        HierarchyError::from(e).into()
    }
}

impl From<ContainerError> for BuildError {
    fn from(e: ContainerError) -> Self {
        HierarchyError::from(e).into()
    }
}

impl From<EgmapError> for BuildError {
    fn from(e: EgmapError) -> Self {
        match e {
            EgmapError::Memory(e) => Self::Memory(e),
            e => Self::Map(e),
        }
    }
}

fn invalid(what: impl Into<String>) -> BuildError {
    HierarchyError::Invalid(what.into()).into()
}

/// Whether the build goes on.
fn go_on(stop: &Stop<'_>) -> Result<(), BuildError> {
    if stop() {
        Err(BuildError::Stopped)
    } else {
        Ok(())
    }
}

/// The map tree and the layout of a request.
struct Stored<'a, S> {
    tree: StoredMap<'a, S>,
    layout: StoredLayout<'a, S>,
    directed: bool,
}

impl<'a, S: ByteSource> Stored<'a, S> {
    fn open(request: &Request<'a, S>) -> Result<Self, BuildError> {
        let (file, key) = (request.file, request.tree);
        let tree = StoredMap::find(file, key)?.ok_or_else(|| invalid("no map tree is stored"))?;
        let layout = StoredLayout::find(file, &layout::key(key.graph(), key)?)?
            .ok_or_else(|| invalid("no layout of the map tree is stored"))?;
        let nodes = [tree.nodes(), layout.nodes(), request.lists.nodes()];
        if nodes != [nodes[0]; 3] || tree.regions() != layout.regions() {
            return Err(invalid("a map tree or a layout of another graph"));
        }
        let record = file.provenance("adjacency.out.index")?.unwrap_or_default();
        let directed = record
            .parameters
            .get("directed")
            .is_some_and(|d| d != "false");
        Ok(Self {
            tree,
            layout,
            directed,
        })
    }
}

/// Writes the map of `request` into `sink`, which is empty, within `plan`: made for the same
/// request with what `memory` has left now, on as many threads as it counts at most. A plan with
/// scratch space needs `scratch`, whose bytes are of no use afterwards. Gives the measures and the
/// layers that are not in the map.
///
/// # Errors
///
/// [`BuildError`]: what is in the sink then is no map.
pub fn build<S: ByteSource + Sync, K: ByteSink, T: ByteSink + Send>(
    request: &Request<'_, S>,
    memory: &Memory,
    plan: &Plan,
    sink: &mut K,
    mut scratch: Option<&mut T>,
) -> Result<Vec<LeftOut>, BuildError> {
    let room = plan::WAITING + widen(plan.workers) * plan::THREAD;
    let room = memory.reserve("map threads", MemoryKind::Anonymous, room);
    let _room = room.map_err(MemoryError::from)?;
    let held = plan.layers.iter().map(layers::Known::held).sum();
    let held = memory.reserve("map layers", MemoryKind::Anonymous, held);
    let _held = held.map_err(MemoryError::from)?;
    if plan.scratch > 0 && scratch.is_none() {
        return Err(invalid("a plan with scratch space, and none is given"));
    }
    let stored = Stored::open(request)?;
    let regions = Regions::read(&stored.tree, memory)?;
    let given = Given::find(request, &regions, memory)?;
    let mut left_out = plan.left_out.clone();
    let mut known = plan.known.clone();
    let mut layers: Vec<_> = plan.layers.iter().collect();
    loop {
        let build = Build {
            request,
            memory,
            plan,
            stored: &stored,
            regions: &regions,
            given: given.as_ref(),
            layers: &layers,
            amounts: Amounts::open(request.file, request.lists, &known)?,
        };
        let Some(past) = build.write(sink, scratch.as_deref_mut())? else {
            return Ok(left_out);
        };
        let what = match past {
            Past::Measure(at) => Asked::Measure(known.remove(at).counted),
            Past::Layer(at) => Asked::Layer(layers.remove(at).place),
        };
        left_out.push(LeftOut { what, why: PAST });
        sink.set_len(0).map_err(EgmapError::from)?;
    }
}

/// The least and the largest amount of a measure, `None` where a sum is past its type.
type Sums = Vec<Option<Ends>>;

/// A build of the map with some measures and layers.
struct Build<'a, S> {
    request: &'a Request<'a, S>,
    memory: &'a Memory,
    plan: &'a Plan,
    stored: &'a Stored<'a, S>,
    regions: &'a Regions,
    given: Option<&'a Given<'a>>,
    layers: &'a [&'a layers::Known],
    amounts: Amounts<'a>,
}

impl<S: ByteSource + Sync> Build<'_, S> {
    /// Writes the map, or gives what of it has a sum past its type.
    fn write<K: ByteSink, T: ByteSink + Send>(
        &self,
        sink: &mut K,
        mut scratch: Option<&mut T>,
    ) -> Result<Option<Past>, BuildError> {
        let (memory, regions) = (self.memory, self.regions);
        let nodes = regions.nodes[0] as usize;
        let info = MapInfo {
            nodes: widen(nodes),
            regions: widen(regions.count()),
            edges: self.plan.edges[0],
            summary: 0,
        };
        let mut writer = MapWriter::create(sink, memory, info)?;
        if let Some(names) = &self.plan.names {
            let (given, stop) = (self.request.names, self.request.stop);
            let fit = self.plan.stages[plan::NAMES].part >= names.runs;
            let spare = scratch.as_deref_mut().filter(|_| !fit);
            names.write(given, stop, memory, &mut writer, spare)?;
        }
        let past = |ends: &Sums| ends.iter().position(Option::is_none);

        let (order, inverse) = frame::order(&self.stored.tree, regions, memory)?;
        let kinds = self.amounts.kinds.iter();
        if nodes > 0 {
            for (name, values) in [("order.map", &order), ("order.inverse", &inverse)] {
                write(&mut writer, name, Values::U32(whole(values)))?;
            }
        }
        for (place, layer) in self.layers.iter().enumerate() {
            let layers = Layers {
                request: self.request,
                regions,
                order: &order,
                memory,
            };
            if !layers.write(&layers::name(place), layer, &mut writer)? {
                return Ok(Some(Past::Layer(place)));
            }
        }
        let (degrees, of_nodes, of_regions) = if nodes == 0 {
            let none: Sums = kinds.map(|_| Some(Ends::default())).collect();
            (Degrees::none(memory)?, none.clone(), none)
        } else {
            self.links(&inverse, &mut writer, scratch)?
        };
        drop(inverse);
        if let Some(past) = past(&of_nodes).or(past(&of_regions)) {
            return Ok(Some(Past::Measure(past)));
        }

        let of_siblings = self.measures(&mut writer)?;
        let of_regions = of_regions.into_iter().zip(of_siblings);
        let of_regions = of_regions.map(|(outer, own)| links::both_ends(outer, own));
        let of_regions: Sums = of_regions.collect();
        if let Some(past) = past(&of_regions) {
            return Ok(Some(Past::Measure(past)));
        }
        let levels = regions.levels(&self.stored.tree, memory)?;

        let undrawn = self.tiles(&order, &degrees, &mut writer)?;
        drop((order, degrees));
        let room = memory.reserve("map metadata", MemoryKind::Anonymous, self.plan.described);
        let _room = room.map_err(MemoryError::from)?;
        let layers = self.layers.iter().map(|layer| layer.describe(self.request));
        let metadata = metadata(
            (self.request, self.stored),
            self.plan.edges[1],
            (levels, undrawn),
            measures(&self.amounts.kinds, of_regions.into_iter().zip(of_nodes)),
            layers.collect::<Result<_, _>>()?,
            self.plan.types,
        )?;
        writer.finish(&metadata)?;
        Ok(None)
    }

    /// Writes the arrays of the links and of the outer rows. Gives the degrees, and the least
    /// and the largest amounts between two nodes and between a region and those of its outer row.
    fn links<K: ByteSink, T: ByteSink + Send>(
        &self,
        inverse: &NodeArray<u32>,
        writer: &mut MapWriter<K>,
        scratch: Option<&mut T>,
    ) -> Result<(Degrees, Sums, Sums), BuildError> {
        let (request, memory, plan) = (self.request, self.memory, self.plan);
        let (file, directed) = (request.file, self.stored.directed);
        let data = file.section("adjacency.out.data")?;
        let source = Compressed::streamed(request.lists, data.data_part(), plan::WINDOW)?;
        let lists = Lists {
            index: request.lists,
            source: &source,
            directed,
            amounts: &self.amounts,
            events: &self.amounts.events(file, request.lists, memory)?,
            inverse: whole(inverse),
            workers: plan.workers,
            stop: request.stop,
        };
        let mut scratch = scratch.filter(|_| plan.ranges > 1).map(Scratch::new);
        let mut scratch = scratch.as_mut();
        let degrees = lists.lengths(memory)?;
        let (spare, most) = (scratch.as_deref_mut(), plan.stages[plan::LINKS].part);
        let mut outer = Outer::new(
            self.regions,
            &self.amounts,
            directed,
            memory,
            (&plan.shape, plan.workers),
            spare,
        )?;
        let spare = scratch.as_deref_mut();
        let of_nodes = if links::narrow(&self.amounts, directed) {
            let add = |rows: &Rows<'_, AtomicU32>, s: Option<&mut _>| outer.add(rows, s);
            lists.write(memory, most, &degrees, writer, spare, add)?
        } else {
            let add = |rows: &Rows<'_, AtomicU64>, s: Option<&mut _>| outer.add(rows, s);
            lists.write(memory, most, &degrees, writer, spare, add)?
        };
        let of_regions = outer.write(writer, scratch)?;
        degrees.write(writer)?;
        Ok((degrees, of_nodes, of_regions))
    }

    /// Writes the matrix, the partners and the arrays of the measures. Gives the least and the
    /// largest amounts between two siblings.
    fn measures<K: ByteSink>(&self, writer: &mut MapWriter<K>) -> Result<Sums, BuildError> {
        let (tree, regions, memory) = (&self.stored.tree, self.regions, self.memory);
        let kinds = &self.amounts.kinds;
        let main = StoredMeasure::open(self.request, &kinds[0].counted)?;
        let of = (&kinds[0], &main);
        let matrix = regions::matrix(tree, regions, of, plan::WINDOW, memory, writer)?;
        let of = |(place, kind): (usize, &amounts::Kind)| {
            go_on(self.request.stop)?;
            let stored = StoredMeasure::open(self.request, &kind.counted)?;
            regions::measure((kind, place), &stored, &matrix, regions, memory, writer)
        };
        kinds.iter().enumerate().map(of).collect()
    }

    /// Writes the region table, the places of the nodes and the tiles, and gives the nodes that
    /// no zoom draws.
    fn tiles<K: ByteSink>(
        &self,
        order: &NodeArray<u32>,
        degrees: &Degrees,
        writer: &mut MapWriter<K>,
    ) -> Result<u64, BuildError> {
        let (layout, regions, memory) = (&self.stored.layout, self.regions, self.memory);
        go_on(self.request.stop)?;
        let discs = regions.place(layout, memory)?;
        regions.write(writer, &discs)?;
        self.given.map_or(Ok(()), |given| given.write(writer))?;
        let places = frame::places(layout, regions, &discs, order, memory)?;
        let main = if order.is_empty() {
            array(memory, "map main members", 1, |_| [NONE; MOST])?
        } else {
            let centres = whole(&places.centres).as_flattened();
            write(writer, "positions", Values::F32(centres))?;
            regions.main_members(order, degrees, memory, writer)?
        };
        let shown = Shown::new(regions, &discs, &places.radius, memory)?;
        let content = Content {
            regions,
            discs: &discs,
            colours: &regions.colours(&discs, memory)?,
            places: &places,
            shown: &shown,
            order,
            degrees,
            main: &main,
            name: self.request.names,
            given: self.given,
            stop: self.request.stop,
        };
        let labels = labels::labels(&content, memory)?;
        let tiles = Tiles {
            content: &content,
            labels: &labels,
            memory,
            room: self.plan.stages[plan::TILES].part,
        };
        tiles.write(writer)?;
        Ok(shown.undrawn)
    }
}

/// What the metadata says of the measures `kinds`, each with its least and its largest amount
/// between two regions and between two nodes.
fn measures(
    kinds: &[amounts::Kind],
    ends: impl Iterator<Item = (Option<Ends>, Option<Ends>)>,
) -> Vec<Measure> {
    let of = |((place, kind), (regions, nodes)): ((usize, &amounts::Kind), _)| {
        let extent = |ends: Option<Ends>| Extent::of(ends.unwrap_or_default(), kind.float());
        Measure {
            name: format!("m{}", place + 1),
            kind: kind.of.clone(),
            between_regions: extent(regions),
            between_nodes: extent(nodes),
        }
    };
    kinds.iter().enumerate().zip(ends).map(of).collect()
}

/// The metadata of the map of `request`, whose graph has `edges` stored edges.
fn metadata<S: ByteSource>(
    (request, stored): (&Request<'_, S>, &Stored<'_, S>),
    edges: u64,
    (levels, undrawn_nodes): (Vec<Level>, u64),
    measures: Vec<Measure>,
    layers: Vec<KnownLayer>,
    types: bool,
) -> Result<Metadata, BuildError> {
    let named = |(place, layer)| (layers::name(place), egmap::Layer::Known(Box::new(layer)));
    Ok(Metadata {
        name: request.name.to_owned(),
        description: request.description.to_owned(),
        attribution: request.attribution.to_owned(),
        zoom: RULE,
        undrawn_nodes,
        source: Source {
            graph: Some(*request.tree.graph().as_bytes()),
            nodes: stored.tree.nodes().into(),
            edges,
            directed: stored.directed,
            view: None,
            hierarchy: Origin::Result {
                operation: request.tree.operation().to_owned(),
                column: None,
                key: request.stored.then(|| digits(request.tree)).transpose()?,
            },
            weight: Some(match request.weight {
                Counted::Pairs => Weight::Pairs,
                Counted::Events => Weight::Events,
                Counted::Sum(column) => Weight::Sum(column.clone()),
            }),
            layout: LayoutKind::NestedDiscs,
            engine: request.engine.to_owned(),
            seed: request.seed.into(),
        },
        measures,
        levels,
        layers: layers.into_iter().enumerate().map(named).collect(),
        node_types: if types {
            request.types.to_owned()
        } else {
            Vec::new()
        },
    })
}

/// Writes the array `name`, whose values are in memory.
fn write<K: ByteSink>(
    writer: &mut MapWriter<K>,
    name: &str,
    values: Values<'_>,
) -> Result<(), BuildError> {
    writer.begin_array(name, values.element(), chunk(values.element()))?;
    writer.write_values(values)?;
    Ok(writer.end_array()?)
}

/// The 16 bytes of the name under which the result of `key` is stored.
fn digits(key: &ResultKey) -> Result<[u8; 16], BuildError> {
    let name = key.section_name()?;
    let mut out = [0; 16];
    for (byte, i) in out.iter_mut().rev().zip(1..) {
        let two = name.get(name.len().saturating_sub(2 * i)..name.len() - 2 * (i - 1));
        let two = two.and_then(|two| u8::from_str_radix(two, 16).ok());
        *byte = two.ok_or_else(|| invalid("a key without its digits"))?;
    }
    Ok(out)
}
