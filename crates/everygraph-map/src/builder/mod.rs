// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The builder of a map file (ADR 0018, `docs/spec/egmap.md`): from a graph file with its map
//! tree, the layout of that tree and its measures, all stored, to a map.
//!
//! The stages, each a function from what the ones before it made:
//!
//! 1. `frame`: the region table and the map order, from the tree.
//! 2. `links`: the lists of the graph in map order, from one pass over them (two for a directed
//!    graph), and `outer`: what joins each region to those around it, from the same records.
//! 3. `regions`: the matrix, the partners and the measures, from the tree's sibling graph and
//!    the stored measures; then the main members.
//! 4. `frame`: the discs and the places on the map, from the layout.
//! 5. `shown` and `labels`: from which zoom each thing is drawn, and has its name.
//! 6. `tiles`: the tiles, zoom after zoom.
//!
//! [`Plan`] counts the memory, the scratch space and the passes before anything is held. The
//! bytes of the map do not depend on it, nor on the threads.

mod amounts;
mod frame;
mod labels;
mod links;
mod outer;
mod plan;
mod regions;
mod runs;
mod shown;
mod text;
mod tiles;

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64};

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::StoredMap;
use everygraph_community::map::measure::Counted;
use everygraph_core::{ByteSink, ByteSource, Memory, MemoryError, widen};
use everygraph_format::adjacency::AdjacencyIndex;
use everygraph_format::container::{Container, ContainerError, ResultKey};
use everygraph_kernels::edge_map::{self, Compressed};

use crate::array::{array, whole};
use crate::egmap::members::{MOST, NONE};
use crate::egmap::{
    EgmapError, Ends, Extent, LayoutKind, MapInfo, MapWriter, Measure, Metadata, Origin, Source,
    Values,
};
use crate::layout::{self, StoredLayout};
use amounts::Amounts;
use frame::Regions;
use labels::Content;
use links::{Degrees, Lists, Rows, chunk};
use outer::Outer;
pub use plan::Plan;
use regions::StoredMeasure;
use runs::Scratch;
use shown::{RULE, Shown};
use tiles::Tiles;

/// Gives the name of a node: appends it to the text.
pub type Name<'a> = dyn Fn(u32, &mut String) -> Result<(), BuildError> + Sync + 'a;

/// What a map is made from, and what it says of itself.
pub struct Request<'a, S> {
    /// The graph file, in memory or mapped where it has a column to add up.
    pub file: &'a Container<S>,
    /// The index of its `adjacency.out`.
    pub lists: &'a AdjacencyIndex,
    /// The key of the map tree. Its layout ([`layout::key`]) and its measures
    /// ([`measure::key`]) are stored too.
    pub tree: &'a ResultKey,
    /// What the map counts, the main measure first. The pairs are always counted, and the
    /// events where a pair repeats.
    pub counted: &'a [Counted],
    /// The names of the nodes.
    pub names: &'a Name<'a>,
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
}

impl<S: ByteSource> fmt::Debug for Request<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Request");
        d.field("tree", self.tree).field("counted", &self.counted);
        d.finish_non_exhaustive()
    }
}

/// A measure that the map has not, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    /// What it counts.
    pub counted: Counted,
    /// Why it is no measure of this map.
    pub why: &'static str,
}

/// Why a stored measure, or one that a stage adds up, is not in the map.
const NOT_STORED: &str = "it is not stored for this map tree";
const PAST: &str = "a sum of it is past its type";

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
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory(e) => e.fmt(f),
            Self::Graph(e) => e.fmt(f),
            Self::Map(e) => e.fmt(f),
        }
    }
}

impl Error for BuildError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::Memory(e) => e,
            Self::Graph(e) => e,
            Self::Map(e) => e,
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
/// scratch space needs `scratch`, whose bytes are of no use afterwards. Gives the measures that
/// are not in the map.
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
    let mut left_out = plan.left_out.clone();
    let mut counted = plan.counted.clone();
    while let Some(past) = attempt(request, &counted, memory, plan, sink, scratch.as_mut())? {
        left_out.push(LeftOut {
            counted: counted.remove(past),
            why: PAST,
        });
        sink.set_len(0).map_err(EgmapError::from)?;
    }
    Ok(left_out)
}

/// Writes the map with the measures `counted`; the place of one whose sums are past its type,
/// which stops it.
fn attempt<S: ByteSource + Sync, K: ByteSink, T: ByteSink + Send>(
    request: &Request<'_, S>,
    counted: &[Counted],
    memory: &Memory,
    plan: &Plan,
    sink: &mut K,
    scratch: Option<&mut T>,
) -> Result<Option<usize>, BuildError> {
    let file = request.file;
    let Stored {
        tree,
        layout,
        directed,
    } = Stored::open(request)?;
    let regions = Regions::read(&tree, memory)?;
    let amounts = Amounts::open(file, request.lists, counted)?;
    let nodes = regions.nodes[0] as usize;
    let info = MapInfo {
        nodes: widen(nodes),
        regions: widen(regions.count()),
        edges: plan.edges[0],
        summary: 0,
    };
    let mut writer = MapWriter::create(sink, memory, info)?;
    let (order, inverse) = frame::order(&tree, &regions, memory)?;
    let none = Some(Ends::default());
    let mut ends: Vec<_> = counted.iter().map(|_| (none, none)).collect();
    let past = |ends: &[(Option<Ends>, Option<Ends>)]| {
        ends.iter().position(|(a, b)| a.is_none() || b.is_none())
    };
    let degrees = if nodes == 0 {
        Degrees::none(memory)?
    } else {
        for (name, values) in [("order.map", &order), ("order.inverse", &inverse)] {
            write(&mut writer, name, Values::U32(whole(values)))?;
        }
        let data = file.section("adjacency.out.data")?;
        let source = Compressed::streamed(request.lists, &data, plan.window)?;
        let lists = Lists {
            source: &source,
            directed,
            amounts: &amounts,
            inverse: whole(&inverse),
        };
        let mut scratch = scratch.map(Scratch::new);
        let mut scratch = scratch.as_mut();
        let degrees = lists.lengths(memory)?;
        let ranges = links::cut(whole(&degrees.links), plan.records);
        let width = (&plan.shape, plan.workers);
        let mut outer = Outer::new::<T>(&regions, &amounts, directed, memory, width, None)?;
        let spare = scratch.as_deref_mut();
        let of_nodes = if directed || amounts.pair_words() > 0 {
            let add = |rows: &Rows<'_, AtomicU64>, s: Option<&mut _>| outer.add(rows, s);
            lists.write(memory, &ranges, &degrees, &mut writer, spare, add)?
        } else {
            let add = |rows: &Rows<'_, AtomicU32>, s: Option<&mut _>| outer.add(rows, s);
            lists.write(memory, &ranges, &degrees, &mut writer, spare, add)?
        };
        let of_regions = outer.write(&mut writer, scratch)?;
        ends = of_regions.into_iter().zip(of_nodes).collect();
        degrees.write(&mut writer)?;
        degrees
    };
    drop(inverse);
    if let Some(past) = past(&ends) {
        return Ok(Some(past));
    }

    let main = StoredMeasure::open(request, &counted[0])?;
    let of_main = (&amounts.kinds[0], &main);
    let matrix = regions::matrix(&tree, &regions, of_main, plan.window, memory, &mut writer)?;
    for (place, (kind, ends)) in amounts.kinds.iter().zip(&mut ends).enumerate() {
        let stored = StoredMeasure::open(request, &kind.counted)?;
        let of = (kind, place);
        let of = regions::measure(of, &stored, &matrix, &regions, memory, &mut writer)?;
        ends.0 = links::both_ends(ends.0, of);
    }
    if let Some(past) = past(&ends) {
        return Ok(Some(past));
    }

    let discs = regions.place(&layout, memory)?;
    regions.write(&mut writer, &discs)?;
    let places = frame::places(&layout, &regions, &discs, &order, memory)?;
    let main = if nodes == 0 {
        array(memory, "map main members", 1, |_| [NONE; MOST])?
    } else {
        write(
            &mut writer,
            "positions",
            Values::F32(whole(&places.centres).as_flattened()),
        )?;
        regions.main_members(&order, &degrees, memory, &mut writer)?
    };
    let shown = Shown::new(&regions, &discs, &places.radius, memory)?;
    let content = Content {
        regions: &regions,
        discs: &discs,
        places: &places,
        shown: &shown,
        order: &order,
        degrees: &degrees,
        main: &main,
        name: request.names,
    };
    let labels = labels::labels(&content, memory)?;
    let tiles = Tiles {
        content: &content,
        labels: &labels,
        memory,
        most: plan.held,
    };
    tiles.write(&mut writer)?;

    let of = |(place, (kind, (regions, nodes))): (usize, (&amounts::Kind, &(Option<Ends>, _)))| {
        let extent = |ends: Option<Ends>| Extent::of(ends.unwrap_or_default(), kind.float());
        Measure {
            name: format!("m{}", place + 1),
            kind: kind.of.clone(),
            between_regions: extent(*regions),
            between_nodes: extent(*nodes),
        }
    };
    let metadata = Metadata {
        name: request.name.to_owned(),
        description: request.description.to_owned(),
        attribution: request.attribution.to_owned(),
        zoom: RULE,
        undrawn_nodes: shown.undrawn,
        source: Source {
            graph: Some(*request.tree.graph().as_bytes()),
            nodes: widen(nodes),
            edges: plan.edges[1],
            directed,
            view: None,
            hierarchy: Origin::Result {
                operation: request.tree.operation().to_owned(),
                column: None,
                key: Some(digits(request.tree)?),
            },
            layout: LayoutKind::NestedDiscs,
            engine: request.engine.to_owned(),
            seed: request.seed.into(),
        },
        measures: amounts
            .kinds
            .iter()
            .zip(&ends)
            .enumerate()
            .map(of)
            .collect(),
        levels: regions.levels(&tree, memory)?,
        layers: BTreeMap::new(),
    };
    writer.finish(&metadata)?;
    Ok(None)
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
