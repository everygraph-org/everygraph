// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`store`] and [`StoredLayout`]: the layout as a result of the graph file
//! (`docs/spec/eg-layout.md`).

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::StoredMap;
use everygraph_core::{ByteSink, ByteSource, Memory, NodeArray};
use everygraph_format::container::{
    Container, ContainerError, GraphIdentity, Provenance, ResultKey, StoredResult, Value, Writer,
};

use super::build::Layout;
use super::{Disc, invalid};
use crate::array::{array, whole_mut};

/// The operation of the result (`results/layout/<key>`).
pub const OPERATION: &str = "layout";
/// The version of the bytes and of the algorithm that fills them, in the key.
pub const VERSION: u32 = 2;

/// The parameter of the key that names the map tree.
pub(super) const TREE: &str = "tree";
const DISCS: &str = "discs";
const RADIUS: &str = "radius";
const PLACES: &str = "places";
/// The parts of the map tree that a layout is a function of, beside the graph.
const INPUTS: [&str; 7] = [
    "parent",
    "nodes",
    "volume",
    "membership",
    "siblings.index",
    "siblings.data",
    "siblings.events",
];

/// The key of the layout of the map tree stored under `tree`, on the graph `graph`.
///
/// # Errors
///
/// None in practice: the names are valid.
pub fn key(graph: GraphIdentity, tree: &ResultKey) -> Result<ResultKey, ContainerError> {
    ResultKey::new(graph, OPERATION, VERSION, true)?.with(TREE, &tree.section_name()?)
}

/// Stores `layout`, made by [`build`](super::build) of `tree`, as the result of `key`
/// with the record `about`; one stored under `key` is replaced. Nothing is stored until
/// the writer commits: a run that stops before leaves the file as it was.
///
/// # Errors
///
/// [`HierarchyError::Invalid`] for a value that is not finite, before anything is written;
/// the errors of the writer. One found after the first write poisons it.
pub fn store<S: ByteSource, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    tree: &StoredMap<'_, S>,
    layout: &Layout,
) -> Result<(), HierarchyError> {
    let discs = || layout.discs.iter().flatten();
    let (radius, places) = (layout.radius.iter(), layout.places.iter().flatten());
    if !discs().chain(radius).chain(places).all(|x| x.is_finite()) {
        return Err(invalid("a value that is not finite"));
    }
    let mut about = about.clone();
    about.inputs.extend(tree.inputs(&INPUTS));
    let head = [layout.discs.len() as u64, layout.position.len() as u64];
    writer.add_result(key, &about, &head)?;
    let places = layout.position.iter().map(|&at| layout.places[at as usize]);
    let written = writer
        .add_result_part(key, DISCS, discs().copied())
        .and_then(|_| writer.add_result_part(key, RADIUS, layout.radius.iter().copied()))
        .and_then(|_| writer.add_result_part(key, PLACES, places.flatten()));
    if written.is_err() {
        writer.poison();
    }
    Ok(written.map(drop)?)
}

/// A layout found in a graph file.
#[derive(Debug)]
pub struct StoredLayout<'f, S> {
    file: &'f Container<S>,
    root: StoredResult<'f, S>,
    regions: u32,
    nodes: u32,
}

impl<'f, S: ByteSource> StoredLayout<'f, S> {
    /// The layout stored under `key` ([`key`]); `None` when there is none for this graph.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for parts that are missing, of another type or of the
    /// wrong length; the file's errors.
    pub fn find(file: &'f Container<S>, key: &ResultKey) -> Result<Option<Self>, HierarchyError> {
        match file.find_result(key)? {
            Some(root) => Self::of(file, root).map(Some),
            None => Ok(None),
        }
    }

    pub(super) fn of(
        file: &'f Container<S>,
        root: StoredResult<'f, S>,
    ) -> Result<Self, HierarchyError> {
        let mut head = [0_u64; 2];
        if root.len() != 2 {
            return Err(invalid("its root does not hold the regions and the nodes"));
        }
        root.read(0, &mut head)?;
        let [regions, nodes] = head.map(u32::try_from);
        let (Ok(regions), Ok(nodes)) = (regions, nodes) else {
            return Err(invalid("too many regions or nodes"));
        };
        let found = Self {
            file,
            root,
            regions,
            nodes,
        };
        for (part, len) in [
            (DISCS, 3 * u64::from(regions)),
            (RADIUS, regions.into()),
            (PLACES, 2 * u64::from(nodes)),
        ] {
            if found.part(part)?.len() != len {
                return Err(invalid(&format!("the part {part} is of another length")));
            }
        }
        Ok(found)
    }

    fn part(&self, name: &str) -> Result<StoredResult<'f, S>, HierarchyError> {
        let part = self.file.result_part(&self.root, name)?;
        part.filter(|p| p.value_type() == f32::TYPE)
            .ok_or_else(|| invalid(&format!("no part {name} of 32-bit floats")))
    }

    /// The number of regions.
    #[must_use]
    pub fn regions(&self) -> u32 {
        self.regions
    }

    /// The number of nodes.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.nodes
    }

    /// The disc of each region in its parent's unit disc; the root's is the unit disc.
    ///
    /// # Errors
    ///
    /// The file's errors and the budget's.
    pub fn discs(&self, memory: &Memory) -> Result<NodeArray<Disc>, HierarchyError> {
        self.rows(DISCS, self.regions, memory)
    }

    /// The radius of the nodes of each leaf in the leaf's unit disc; 0 for a region that
    /// is no leaf.
    ///
    /// # Errors
    ///
    /// As [`discs`](Self::discs).
    pub fn radius(&self, memory: &Memory) -> Result<NodeArray<f32>, HierarchyError> {
        let mut out = array(memory, "stored layout", self.regions as usize, |_| 0.0)?;
        self.part(RADIUS)?.read(0, whole_mut(&mut out))?;
        Ok(out)
    }

    /// Reads the radii of [`radius`](Self::radius) through a small buffer: a function that is
    /// asked for each region, in order.
    pub(crate) fn each_radius(
        &self,
    ) -> Result<impl FnMut(u32) -> Result<f32, HierarchyError> + '_, HierarchyError> {
        const PIECE: usize = 1024;
        let part = self.part(RADIUS)?;
        let mut buffer = [0.0; PIECE];
        Ok(move |g: u32| {
            let at = g as usize % PIECE;
            if at == 0 {
                let len = PIECE.min(self.regions.saturating_sub(g) as usize);
                part.read(g.into(), &mut buffer[..len])?;
            }
            Ok(buffer[at])
        })
    }

    /// The centre of each node in its leaf's unit disc.
    ///
    /// # Errors
    ///
    /// As [`discs`](Self::discs).
    pub fn places(&self, memory: &Memory) -> Result<NodeArray<[f32; 2]>, HierarchyError> {
        self.rows(PLACES, self.nodes, memory)
    }

    /// Part `name`, `rows` rows of `N` values.
    fn rows<const N: usize>(
        &self,
        name: &str,
        rows: u32,
        memory: &Memory,
    ) -> Result<NodeArray<[f32; N]>, HierarchyError> {
        let mut out = array(memory, "stored layout", rows as usize, |_| [0.0; N])?;
        self.part(name)?
            .read(0, whole_mut(&mut out).as_flattened_mut())?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use everygraph_community::map::measure::{self, Counted::Pairs};
    use everygraph_community::map::{self, MapOptions, StoredMap};
    use everygraph_core::{Memory, MemorySource};
    use everygraph_fixtures::file;
    use everygraph_format::container::{Container, Provenance, ResultKey, Writer};
    use everygraph_kernels::edge_map::{Raw, Settings};

    use super::super::{Plan, build};
    use super::{Layout, StoredLayout, key, store};
    use crate::array::whole_mut;

    /// The bytes of a file with the graph of `offsets` and `targets`, the map tree of
    /// `communities` and its measure of the pairs, and the key of the tree.
    fn mapped(offsets: &[u64], targets: &[u32], communities: &[u32]) -> (Vec<u8>, ResultKey) {
        let lists = Raw::new(offsets, targets).unwrap();
        let (memory, settings) = (Memory::unlimited(), Settings::default());
        let options = MapOptions::default();
        let made = map::build(&lists, &memory, settings, communities, &options).unwrap();
        let mut w = file::undirected(offsets, targets);
        let tree = map::key(w.graph_identity().unwrap(), &options).unwrap();
        let about = Provenance::default();
        map::store(&mut w, &tree, &about, &lists, &memory, settings, &made).unwrap();
        w.commit().unwrap();
        let bytes = w.into_sink().into_inner();
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let stored = StoredMap::find(&file, &tree).unwrap().unwrap();
        let pairs = measure::measure(&file, &stored, &Pairs, &memory, settings).unwrap();
        let mut w = Writer::update(MemorySource::new(bytes)).unwrap();
        let key = measure::key(tree.graph(), &tree, &Pairs).unwrap();
        measure::store(&mut w, &key, &about, &pairs).unwrap();
        w.commit().unwrap();
        (w.into_sink().into_inner(), tree)
    }

    /// The radii come through the small buffer as they are in the file, past its end too, and the
    /// layout that was stored has the same nodes.
    #[test]
    fn the_radius_of_each_region_is_read_in_order() {
        // 3,000 communities of two nodes.
        let nodes = 6_000_u32;
        let offsets: Vec<u64> = (0..=nodes.into()).collect();
        let targets: Vec<u32> = (0..nodes).map(|v| v ^ 1).collect();
        let communities: Vec<u32> = (0..nodes).map(|v| v / 2).collect();
        let (bytes, tree) = mapped(&offsets, &targets, &communities);
        let (memory, settings) = (Memory::unlimited(), Settings::default());
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let read = StoredMap::find(&file, &tree).unwrap().unwrap();
        let plan = Plan::new(&read, &memory, 1, 0, 4096).unwrap();
        let lists = Raw::new(&offsets, &targets).unwrap();
        let layout = build(&read, &lists, false, &memory, settings, &plan).unwrap();
        let key = key(tree.graph(), &tree).unwrap();
        let mut w = Writer::update(MemorySource::new(bytes.clone())).unwrap();
        store(&mut w, &key, &Provenance::default(), &read, &layout).unwrap();
        w.commit().unwrap();
        let file = Container::open(MemorySource::new(w.into_sink().into_inner())).unwrap();
        let stored = StoredLayout::find(&file, &key).unwrap().unwrap();
        let radius = stored.radius(&memory).unwrap();
        assert!(radius.len() > 3_000);
        let leaf = read.membership(&memory).unwrap();
        let places = stored.places(&memory).unwrap();
        for (v, (&l, &[x, y])) in (0..).zip(leaf.iter().zip(places.iter())) {
            assert_eq!(layout.node(v, l), [x, y, radius[l as usize]], "node {v}");
        }
        let mut each = stored.each_radius().unwrap();
        for (x, r) in (0..).zip(radius.iter()) {
            assert_eq!(each(x).unwrap(), *r, "region {x}");
        }
    }

    /// Whatever made it, a value that is not finite is refused before anything is written,
    /// and the writer goes on.
    #[test]
    fn a_value_that_is_not_finite_is_never_stored() {
        let (offsets, targets) = ([0, 1, 2], [1, 0]);
        let lists = Raw::new(&offsets, &targets).unwrap();
        let (memory, settings) = (Memory::unlimited(), Settings::default());
        let (bytes, tree) = mapped(&offsets, &targets, &[0, 0]);
        let about = Provenance::default();
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let read = StoredMap::find(&file, &tree).unwrap().unwrap();
        let plan = Plan::new(&read, &memory, 1, 0, 4096).unwrap();
        let mut layout = build(&read, &lists, false, &memory, settings, &plan).unwrap();
        let key = key(tree.graph(), &tree).unwrap();
        let mut w = Writer::update(MemorySource::new(bytes.clone())).unwrap();
        type Value = fn(&mut Layout) -> &mut f32;
        let parts: [Value; 3] = [
            |l| &mut whole_mut(&mut l.discs)[1][2],
            |l| &mut whole_mut(&mut l.radius)[1],
            |l| &mut whole_mut(&mut l.places)[1][0],
        ];
        for value in parts {
            for bad in [f32::NAN, f32::INFINITY] {
                let good = std::mem::replace(value(&mut layout), bad);
                let refused = store(&mut w, &key, &about, &read, &layout).unwrap_err();
                assert!(
                    refused.to_string().contains("a value that is not finite"),
                    "{refused}"
                );
                *value(&mut layout) = good;
            }
        }
        w.commit().unwrap();
        let file = Container::open(MemorySource::new(w.into_sink().into_inner())).unwrap();
        assert!(StoredLayout::find(&file, &key).unwrap().is_none());
    }
}
