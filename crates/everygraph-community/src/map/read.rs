// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`StoredMap`]: a stored map tree, read part by part.

use everygraph_core::{
    ByteSource, Memory, MemoryError, MemoryKind, MemorySource, NodeArray, index, le,
};
use everygraph_format::adjacency::AdjacencyEvents;
use everygraph_format::columns::{
    BatchLayout, ColumnError, ColumnLayout, ColumnReader, SectionNames,
};
use everygraph_format::container::{
    Container, ContainerError, Entry, Input, ResultKey, SECTION_INPUT, StoredResult,
};
use everygraph_kernels::edge_map::Compressed;

use super::Kind;
use super::store::{
    INTERNAL, KIND, MEMBERSHIP, NODES, OPERATION, PARENT, SIBLINGS, VOLUME, children_of, decode,
    invalid,
};
use crate::array::{Whole, array};
use crate::hierarchy::read::{
    adjacency, adjacency_bytes, column, in_memory, typed, with_adjacency,
};
use crate::hierarchy::{HierarchyError, StoredQuotient};
use crate::quality::CommunityTable;

/// The counts of a region of a stored map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionCounts {
    /// Its nodes.
    pub nodes: u32,
    /// The regions whose parent it is; none for a leaf.
    pub children: u32,
    /// The weight of the pairs inside it: how many they are, and its loops.
    pub internal: u64,
}

/// A map tree found in a graph file: see [`StoredMap::find`]. Region 0 is the root;
/// regions are numbered breadth first, the children of each region together, by
/// decreasing node count, then smallest node.
#[derive(Debug)]
pub struct StoredMap<'f, S> {
    file: &'f Container<S>,
    root: StoredResult<'f, S>,
    regions: u32,
    nodes: u32,
    built: bool,
}

impl<'f, S: ByteSource> StoredMap<'f, S> {
    /// The map stored under `key` ([`key`](super::key)); `None` when there is none for this graph.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for parts missing or of the wrong length; the
    /// file's errors.
    pub fn find(file: &'f Container<S>, key: &ResultKey) -> Result<Option<Self>, HierarchyError> {
        match file.find_result(key)? {
            Some(root) => Self::of(file, root).map(Some),
            None => Ok(None),
        }
    }

    pub(crate) fn of(
        file: &'f Container<S>,
        root: StoredResult<'f, S>,
    ) -> Result<Self, HierarchyError> {
        if root.len() != 3 {
            return Err(invalid(
                "its root does not hold the regions, the nodes and the super level",
            ));
        }
        let mut head = [0_u64; 3];
        root.read(0, &mut head)?;
        let regions = u32::try_from(head[0]).map_err(|_| invalid("too many regions"))?;
        let nodes = u32::try_from(head[1]).map_err(|_| invalid("too many nodes"))?;
        if regions == 0 || head[2] > 1 {
            return Err(invalid("a root that cannot be"));
        }
        let m = Self {
            file,
            root,
            regions,
            nodes,
            built: head[2] == 1,
        };
        let lengths = [
            (
                PARENT,
                typed::<u32, S>(file, &m.root, PARENT)?.len(),
                regions,
            ),
            (KIND, typed::<u32, S>(file, &m.root, KIND)?.len(), regions),
            (NODES, typed::<u32, S>(file, &m.root, NODES)?.len(), regions),
            (
                INTERNAL,
                typed::<u64, S>(file, &m.root, INTERNAL)?.len(),
                regions,
            ),
            (
                VOLUME,
                typed::<u64, S>(file, &m.root, VOLUME)?.len(),
                regions,
            ),
            (
                MEMBERSHIP,
                typed::<u32, S>(file, &m.root, MEMBERSHIP)?.len(),
                nodes,
            ),
        ];
        if let Some((name, _, _)) = lengths
            .iter()
            .find(|(_, len, want)| *len != u64::from(*want))
        {
            return Err(invalid(&format!("the part {name} is of another length")));
        }
        Ok(m)
    }

    /// The number of regions, the root included.
    #[must_use]
    pub fn regions(&self) -> u32 {
        self.regions
    }

    /// The number of nodes of the graph.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.nodes
    }

    /// Whether the map has a super level: the decision a rebuild keeps within its band.
    #[must_use]
    pub fn super_level(&self) -> bool {
        self.built
    }

    /// The parent of every region; the root is its own.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for a parent that is not a region; the file's errors
    /// and the budget's.
    pub fn parents(&self, memory: &Memory) -> Result<NodeArray<u32>, HierarchyError> {
        let parents: NodeArray<u32> = column(self.file, &self.root, memory, PARENT)?;
        if parents.iter().any(|&p| p >= self.regions) {
            return Err(invalid("a parent that is not a region"));
        }
        Ok(parents)
    }

    /// The kind of every region.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for a code that is not a kind; as
    /// [`parents`](Self::parents).
    pub fn kinds(&self, memory: &Memory) -> Result<NodeArray<Kind>, HierarchyError> {
        let codes: NodeArray<u32> = column(self.file, &self.root, memory, KIND)?;
        if codes.iter().any(|&c| decode(c).is_none()) {
            return Err(invalid("a kind that is not one"));
        }
        Ok(array(memory, "map kinds", codes.len(), |x| {
            decode(codes[x]).unwrap_or(Kind::Root)
        })?)
    }

    /// One row per region: nodes, internal weight and volume, as
    /// [`Hierarchy::table`](crate::hierarchy::Hierarchy::table).
    ///
    /// # Errors
    ///
    /// As [`parents`](Self::parents).
    pub fn table(&self, memory: &Memory) -> Result<CommunityTable, HierarchyError> {
        Ok(CommunityTable {
            nodes: column(self.file, &self.root, memory, NODES)?,
            internal: column(self.file, &self.root, memory, INTERNAL)?,
            volume: column(self.file, &self.root, memory, VOLUME)?,
            skew: None,
            weight_scale: None,
        })
    }

    /// Calls `f` with every region in order and its counts, read through small buffers: what a
    /// plan counts before it holds anything.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for parents that are not numbered breadth first, the
    /// children of a region together; the file's errors.
    pub fn each_region(&self, mut f: impl FnMut(u32, RegionCounts)) -> Result<(), HierarchyError> {
        const PIECE: usize = 1024;
        let pairs = typed::<u64, S>(self.file, &self.root, INTERNAL)?;
        let mut internal = [0_u64; PIECE];
        let nodes = typed::<u32, S>(self.file, &self.root, NODES)?;
        let parents = typed::<u32, S>(self.file, &self.root, PARENT)?;
        let mut buffers = [[0_u32; PIECE]; 2];
        // The value `x` of `part`; each is asked for once, in order.
        let read = |part: &StoredResult<'_, S>, buffer: &mut [u32; PIECE], x: u32| {
            let at = x as usize % PIECE;
            if at == 0 {
                let len = PIECE.min((self.regions - x) as usize);
                part.read(u64::from(x), &mut buffer[..len])?;
            }
            Ok::<u32, HierarchyError>(buffer[at])
        };
        let [sizes, above] = &mut buffers;
        // The next region that is no child yet, and its parent; the root is no child.
        let mut parent = |child: u32| match child < self.regions {
            true => read(&parents, above, child).map(Some),
            false => Ok(None),
        };
        parent(0)?;
        let mut child = 1;
        let mut next = parent(child)?;
        for x in 0..self.regions {
            let first = child;
            while next == Some(x) {
                child += 1;
                next = parent(child)?;
            }
            let at = x as usize % PIECE;
            if at == 0 {
                let len = PIECE.min((self.regions - x) as usize);
                pairs.read(u64::from(x), &mut internal[..len])?;
            }
            let counts = RegionCounts {
                nodes: read(&nodes, sizes, x)?,
                children: child - first,
                internal: internal[at],
            };
            f(x, counts);
        }
        if next.is_some() {
            return Err(invalid(
                "regions not numbered breadth first, children together",
            ));
        }
        Ok(())
    }

    /// The leaf holding every node.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for a value that is not a region; as
    /// [`parents`](Self::parents).
    pub fn membership(&self, memory: &Memory) -> Result<NodeArray<u32>, HierarchyError> {
        let m: NodeArray<u32> = column(self.file, &self.root, memory, MEMBERSHIP)?;
        if m.iter().any(|&x| x >= self.regions) {
            return Err(invalid("a membership that is not a region"));
        }
        Ok(m)
    }

    /// The map of the result section `name`; `None` when
    /// the file has none of its graph by that name, or it is stale.
    ///
    /// # Errors
    ///
    /// As [`find`](Self::find).
    pub fn named(file: &'f Container<S>, name: &str) -> Result<Option<Self>, HierarchyError> {
        let listed = file.results()?;
        let found = listed.iter().find(|r| {
            r.name == name
                && r.provenance.operation == OPERATION
                && r.of_this_graph
                && r.changed.is_empty()
        });
        found
            .map(|r| Self::of(file, file.listed_result(r)?))
            .transpose()
    }

    /// Its parts `names`, as the lineage of a result computed from them
    /// (`docs/spec/eg-container.md` § 6).
    #[must_use]
    pub fn inputs(&self, names: &[&str]) -> Vec<Input> {
        names
            .iter()
            .filter_map(|part| self.file.result_part_entry(&self.root, part))
            .map(section_input)
            .collect()
    }

    /// The sibling graph: an entry between two children of one region, weighted by the
    /// pairs of nodes between them, read from a file held in memory.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] when the file is not in memory or the parts break
    /// the adjacency format.
    pub fn siblings(&self) -> Result<StoredQuotient<'f>, HierarchyError> {
        adjacency(self.file, &self.root, SIBLINGS, self.regions)
    }

    /// The most that [`read_siblings`](Self::read_siblings) holds, and the most that one
    /// reader of its lists holds, made for `window`, for batches of `batch` entries and for
    /// calls of at most 64 lists, when no region has more than `widest` children.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] when a part is missing.
    pub fn sibling_bytes(
        &self,
        widest: u32,
        window: usize,
        batch: usize,
    ) -> Result<(u64, u64), HierarchyError> {
        let (held, data) = adjacency_bytes(self.file, &self.root, SIBLINGS)?;
        let entries = u64::from(self.regions) * u64::from(widest);
        let reader = Compressed::reader_bytes(self.regions, entries, data, widest, window, batch);
        Ok((held, reader))
    }

    /// Calls `f` with the sibling graph: its lists, and the weight of each entry as its
    /// events, `None` when every entry weighs 1. The file may be in memory, mapped or
    /// neither: lists that are not in memory are read in windows of `window` bytes
    /// ([`Compressed::streamed`]). The index and the weights are held in `memory`
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] when the parts break the adjacency format; the errors
    /// of `f`, the file's and the budget's.
    pub fn read_siblings<R>(
        &self,
        memory: &Memory,
        window: usize,
        f: impl FnOnce(&Compressed<'_>, Option<&AdjacencyEvents<'_>>) -> Result<R, HierarchyError>,
    ) -> Result<R, HierarchyError>
    where
        S: Sync,
    {
        with_adjacency(
            self.file,
            &self.root,
            SIBLINGS,
            self.regions,
            (memory, window),
            f,
        )
    }
}

/// The tree of a stored map, checked as far as walking it needs.
pub(super) struct Regions {
    /// The parent of each region.
    pub(super) parent: NodeArray<u32>,
    /// The regions above each region.
    pub(super) depth: NodeArray<u32>,
    /// The number of children of each region.
    pub(super) children: NodeArray<u32>,
    /// The leaf holding each node.
    pub(super) membership: NodeArray<u32>,
}

impl Regions {
    pub(super) fn read<S: ByteSource>(
        tree: &StoredMap<'_, S>,
        memory: &Memory,
    ) -> Result<Self, HierarchyError> {
        let parent = tree.parents(memory)?;
        let r = parent.len();
        let numbered = parent[0] == 0
            && (1..r).all(|x| (parent[x] as usize) < x && (x == 1 || parent[x] >= parent[x - 1]));
        if !numbered {
            return Err(invalid(
                "regions not numbered breadth first, children together",
            ));
        }
        let mut depth = array(memory, "map depths", r, |_| 0_u32)?;
        for x in 1..r {
            depth[x] = depth[parent[x] as usize] + 1;
        }
        let children = children_of(memory, parent.whole())?;
        let membership = tree.membership(memory)?;
        if membership.iter().any(|&l| children[l as usize] > 0) {
            return Err(invalid("a node in a region with children"));
        }
        Ok(Self {
            parent,
            depth,
            children,
            membership,
        })
    }

    /// The parents, the rest being freed.
    pub(super) fn into_parent(self) -> NodeArray<u32> {
        self.parent
    }

    /// The children of the lowest common ancestor of the leaves `a` and `b` that hold
    /// them.
    pub(super) fn siblings(&self, mut a: u32, mut b: u32) -> (u32, u32) {
        let up = |x: u32| self.parent[x as usize];
        while self.depth[a as usize] > self.depth[b as usize] {
            a = up(a);
        }
        while self.depth[b as usize] > self.depth[a as usize] {
            b = up(b);
        }
        while up(a) != up(b) {
            (a, b) = (up(a), up(b));
        }
        (a, b)
    }
}

/// Refuses the work of `purpose` when the budget has not the `bytes` it holds at most, with
/// what a page backend adds to its arrays, of which it holds at most 13 at once.
pub(super) fn declared(
    memory: &Memory,
    purpose: &'static str,
    bytes: u64,
) -> Result<(), MemoryError> {
    let need = bytes.saturating_add(memory.pages().rounding().most(13));
    memory
        .reserve(purpose, MemoryKind::Anonymous, need)
        .map(drop)
        .map_err(MemoryError::from)
}

/// Whether two results of one operation have the same parts: their names, which say the
/// direction of a measure, and their values.
pub(super) fn same<T: PartialEq>(
    a: &[(&'static str, NodeArray<T>)],
    b: &[(&'static str, NodeArray<T>)],
) -> bool {
    let mut both = a.iter().zip(b);
    both.all(|(a, b)| a.0 == b.0 && a.1.whole() == b.1.whole())
}

/// The rows of a property column of a file in memory.
#[derive(Debug)]
pub(super) struct Rows<'f> {
    pub(super) layout: ColumnLayout,
    pub(super) bytes: &'f [u8],
}

impl<'f> Rows<'f> {
    /// Column `column` of `scope`, its layout and its bytes checked against each other.
    pub(super) fn open<S: ByteSource>(
        file: &'f Container<S>,
        scope: &str,
        column: &str,
    ) -> Result<Self, HierarchyError> {
        let names = SectionNames::new(scope, column);
        let bytes = |name: &str| {
            if file.get(name).is_none() {
                let what = format!("no column {column} in {scope}");
                return Err(HierarchyError::Invalid(what));
            }
            in_memory(file, name)?.ok_or_else(|| invalid("the file is not in memory"))
        };
        let (layout, bytes) = (bytes(&names.layout)?, bytes(&names.column)?);
        let broken = |e: ColumnError| match e {
            ColumnError::Container(e) => HierarchyError::File(e),
            ColumnError::Read(e) => HierarchyError::File(ContainerError::Read(e)),
            e => HierarchyError::Invalid(e.to_string()),
        };
        let layout = ColumnLayout::parse(layout).map_err(broken)?;
        ColumnReader::open(&layout, MemorySource::new(bytes)).map_err(broken)?;
        Ok(Self { layout, bytes })
    }

    /// The batch of row `row`, and its place there.
    fn place(&self, row: u64) -> (&BatchLayout, usize) {
        let per = self.layout.batch_rows();
        (&self.layout.batches()[index(row / per)], index(row % per))
    }

    /// Whether row `row` has a value.
    pub(super) fn valid(&self, row: u64) -> bool {
        let (batch, at) = self.place(row);
        batch.validity.is_empty()
            || self.bytes[index(batch.validity.start) + at / 8] >> (at % 8) & 1 == 1
    }

    /// The bytes of row `row`, those of a null row 0.
    pub(super) fn raw(&self, row: u64) -> &'f [u8] {
        let (batch, at) = self.place(row);
        let size = index(self.layout.ty().width());
        &self.bytes[index(batch.values.start) + at * size..][..size]
    }

    /// The integer of row `row` in `N` bytes, `signed` or not, and whether it is negative.
    pub(super) fn integer<const N: usize>(&self, row: u64, signed: bool) -> ([u8; N], bool) {
        let raw = self.raw(row);
        let negative = signed && raw.last().is_some_and(|&b| b >= 0x80);
        let mut out = [if negative { 0xff } else { 0 }; N];
        out[..raw.len()].copy_from_slice(raw);
        (out, negative)
    }

    /// The float of row `row`, of a column of floats.
    pub(super) fn float(&self, row: u64) -> f64 {
        let raw = self.raw(row);
        if raw.len() == 4 {
            f32::from_le_bytes(le::array(raw, 0)).into()
        } else {
            f64::from_le_bytes(le::array(raw, 0))
        }
    }
}

/// The input that a result computed from column section `section` names: its digest, or the
/// section itself for a column of a result, which has none (`docs/spec/eg-container.md` § 6).
pub(super) fn column_input<S: ByteSource>(
    file: &Container<S>,
    section: &str,
) -> Result<Option<Input>, HierarchyError> {
    let digest = file.column_digest(section)?.map(|d| d.input(section));
    Ok(digest.or_else(|| file.get(section).map(section_input)))
}

fn section_input(e: &Entry) -> Input {
    Input {
        name: e.name.to_string(),
        bytes: e.len,
        modified: None,
        algorithm: SECTION_INPUT.to_owned(),
        digest: Vec::from(e.hash),
    }
}
