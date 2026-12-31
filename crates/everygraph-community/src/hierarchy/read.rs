// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Hierarchy`]: a stored hierarchy, read part by part.

use std::iter;

use everygraph_core::{ByteSource, Memory, MemoryKind, NodeArray, SEGMENT_ALIGN, par, widen};
use everygraph_format::adjacency::{AdjacencyEvents, AdjacencyIndex};
use everygraph_format::container::{
    Container, Entry, Kind, Provenance, ResultKey, StoredResult, Value,
};
use everygraph_kernels::edge_map::{Compressed, Error};

use super::{
    HierarchyError, INTERNAL, MEMBERSHIP, NODES, PARENT, QUOTIENT, SKEW, VOLUME, WEIGHT,
    WEIGHT_SCALE, beyond, directed, part,
};
use crate::array::{GRAIN, Whole, array};
use crate::quality::CommunityTable;
use crate::weights::SCALES;

/// A hierarchy found in a graph file: see [`Hierarchy::find`].
#[derive(Debug)]
pub struct Hierarchy<'f, S> {
    file: &'f Container<S>,
    root: StoredResult<'f, S>,
    levels: u32,
    nodes: u32,
    /// The communities of each level, level 1 first.
    counts: Vec<u32>,
    weight_scale: Option<i32>,
}

/// What the entries of a stored quotient or sibling graph weigh, in units of `2^-s`.
#[derive(Clone, Copy, Debug)]
pub struct StoredWeights<'a> {
    /// `None` when every entry has one.
    events: Option<&'a AdjacencyEvents<'a>>,
    /// The events that an entry has beyond its weight ([`beyond`]).
    beyond: u64,
}

impl StoredWeights<'_> {
    /// The weights of the entries from `entry` on, in their order.
    ///
    /// # Errors
    ///
    /// When the section is damaged.
    pub fn starting_at(
        &self,
        entry: u64,
    ) -> Result<impl Iterator<Item = u64> + '_, HierarchyError> {
        let mut counted = match self.events {
            Some(events) => Some(events.multiplicities_from(entry)?),
            None => None,
        };
        let beyond = self.beyond;
        Ok(iter::from_fn(move || {
            let events = match &mut counted {
                Some(counted) => counted.next()?,
                None => 1,
            };
            Some(events - beyond)
        }))
    }

    /// Whether their sums could pass a `u64`.
    pub(crate) fn too_heavy(&self) -> bool {
        self.events.is_some_and(|e| e.events() >= MAX_EVENTS)
    }
}

/// The events of a stored graph past which its sums could overflow: Leiden's limit.
const MAX_EVENTS: u64 = 1 << 62;

impl<'f, S: ByteSource> Hierarchy<'f, S> {
    /// The hierarchy stored under `key` ([`key`](super::key)); `None` when there is none
    /// for this graph. Reads the record and the length of each part.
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

    /// The hierarchy whose root is `root`.
    pub(crate) fn of(
        file: &'f Container<S>,
        root: StoredResult<'f, S>,
    ) -> Result<Self, HierarchyError> {
        let mut head = [0_u64; 2];
        if root.len() != 2 {
            return Err(invalid("its root does not hold the levels and the nodes"));
        }
        root.read(0, &mut head)?;
        let levels = u32::try_from(head[0]).map_err(|_| invalid("too many levels"))?;
        let nodes = u32::try_from(head[1]).map_err(|_| invalid("too many nodes"))?;
        if levels == 0 || u64::from(levels) > u64::from(nodes).max(1) {
            return Err(invalid("a number of levels that cannot be"));
        }
        let weight_scale = weight_scale(root.provenance())?;
        let mut h = Self {
            file,
            root,
            levels,
            nodes,
            counts: Vec::new(),
            weight_scale,
        };
        for level in 1..=levels {
            let count = h.typed::<u32>(&part(level, NODES))?.len();
            h.counts
                .push(u32::try_from(count).map_err(|_| invalid("too many communities"))?);
        }
        for level in 1..=levels {
            let count = u64::from(h.counts[level as usize - 1]);
            for name in [INTERNAL, VOLUME] {
                if h.typed::<u64>(&part(level, name))?.len() != count {
                    return Err(invalid("a table column of another length than the level"));
                }
            }
            if h.skewed() && h.typed::<u64>(&part(level, SKEW))?.len() != count {
                return Err(invalid("skews of another length than the level"));
            }
            if level > 1 && h.typed::<u32>(&part(level, PARENT))?.len() != count {
                return Err(invalid("parents of another length than the level"));
            }
        }
        if h.typed::<u32>(MEMBERSHIP)?.len() != u64::from(nodes) {
            return Err(invalid("a membership of another length than the graph"));
        }
        Ok(h)
    }

    /// Whether its run read the directions of the weights.
    fn skewed(&self) -> bool {
        self.weight_scale.is_some() && directed(&self.root.provenance().parameters)
    }

    /// Part `name`, holding values of type `T`.
    fn typed<T: Value>(&self, name: &str) -> Result<StoredResult<'f, S>, HierarchyError> {
        typed::<T, S>(self.file, &self.root, name)
    }

    /// Part `name`, read whole into a column.
    fn column<T: Value + Default + Send>(
        &self,
        memory: &Memory,
        name: &str,
    ) -> Result<NodeArray<T>, HierarchyError> {
        column(self.file, &self.root, memory, name)
    }

    /// The number of levels; level 1 is the coarsest, the partition.
    #[must_use]
    pub fn levels(&self) -> u32 {
        self.levels
    }

    /// The number of nodes of the graph.
    #[must_use]
    pub fn nodes(&self) -> u32 {
        self.nodes
    }

    /// The number of communities at `level`.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Argument`] for a level that does not exist.
    pub fn count(&self, level: u32) -> Result<u32, HierarchyError> {
        level
            .checked_sub(1)
            .and_then(|l| self.counts.get(l as usize))
            .copied()
            .ok_or(HierarchyError::Argument("no such level"))
    }

    /// The community table of `level`, one row per community in id order: input nodes,
    /// internal weight and volume ([`CommunityTable::cut`] gives the weight to the rest), and
    /// the skew where the run read directions. On an unweighted graph the weights are counts of
    /// pairs, a kept loop inside.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Argument`] for a level that does not exist;
    /// [`HierarchyError::Invalid`] for a row whose internal weight is above half its
    /// volume, or its skew above it; the file's errors and the budget's.
    pub fn table(&self, level: u32, memory: &Memory) -> Result<CommunityTable, HierarchyError> {
        self.count(level)?;
        let table = CommunityTable {
            nodes: self.column(memory, &part(level, NODES))?,
            internal: self.column(memory, &part(level, INTERNAL))?,
            volume: self.column(memory, &part(level, VOLUME))?,
            skew: self
                .skewed()
                .then(|| self.skews(level, memory))
                .transpose()?,
            weight_scale: self.weight_scale,
        };
        inside_its_volume(&table)?;
        if let Some(skew) = &table.skew
            && skew
                .iter()
                .zip(table.volume.iter())
                .any(|(d, &s)| d.unsigned_abs() > s)
        {
            return Err(invalid("a skew above its volume"));
        }
        Ok(table)
    }

    /// The skews of `level`, stored as their bits.
    fn skews(&self, level: u32, memory: &Memory) -> Result<NodeArray<i64>, HierarchyError> {
        let bits: NodeArray<u64> = self.column(memory, &part(level, SKEW))?;
        let of = |c: usize| bits[c].cast_signed();
        Ok(array(memory, "community skews", bits.len(), of)?)
    }

    /// The community at `level − 1` of each community at `level`; `None` at level 1.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for a parent beyond the count of the level above; as
    /// [`table`](Self::table).
    pub fn parents(
        &self,
        level: u32,
        memory: &Memory,
    ) -> Result<Option<NodeArray<u32>>, HierarchyError> {
        self.count(level)?;
        if level == 1 {
            return Ok(None);
        }
        self.parents_of(level, memory).map(Some)
    }

    /// The parents of `level`, from 2 up.
    fn parents_of(&self, level: u32, memory: &Memory) -> Result<NodeArray<u32>, HierarchyError> {
        let parents = self.column(memory, &part(level, PARENT))?;
        below(parents.whole(), self.counts[level as usize - 2], "a parent")?;
        Ok(parents)
    }

    /// The community at `level` of every node.
    ///
    /// # Errors
    ///
    /// As [`parents`](Self::parents).
    pub fn membership(
        &self,
        level: u32,
        memory: &Memory,
    ) -> Result<NodeArray<u32>, HierarchyError> {
        self.count(level)?;
        let mut m = self.column::<u32>(memory, MEMBERSHIP)?;
        below(
            m.whole(),
            self.counts[self.levels as usize - 1],
            "a membership",
        )?;
        for at in (level + 1..=self.levels).rev() {
            let parents = self.parents_of(at, memory)?;
            par::for_each_chunk_mut(m.whole_mut(), GRAIN, |_, chunk| {
                for c in chunk {
                    *c = parents[*c as usize];
                }
            });
        }
        Ok(m)
    }

    /// The communities that hold community `community` of `level`, at levels `level − 1`
    /// down to 1. Reads one value per level.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Argument`] for a level or a community that does not exist;
    /// [`HierarchyError::Invalid`] for a parent beyond its level's count.
    pub fn ancestors(&self, level: u32, community: u32) -> Result<Vec<u32>, HierarchyError> {
        if community >= self.count(level)? {
            return Err(HierarchyError::Argument("no such community"));
        }
        let mut out = Vec::new();
        let mut c = community;
        for at in (2..=level).rev() {
            let mut p = [0_u32];
            self.typed::<u32>(&part(at, PARENT))?
                .read(u64::from(c), &mut p)?;
            if p[0] >= self.counts[at as usize - 2] {
                return Err(invalid("a parent beyond the level above"));
            }
            c = p[0];
            out.push(c);
        }
        Ok(out)
    }

    /// The communities at the finer level `at` inside community `community` of `level`,
    /// in id order.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Argument`] for levels or a community that do not exist, or
    /// `at` not below `level`; as [`parents`](Self::parents).
    pub fn descendants(
        &self,
        level: u32,
        community: u32,
        at: u32,
        memory: &Memory,
    ) -> Result<Vec<u32>, HierarchyError> {
        if community >= self.count(level)? || at <= level {
            return Err(HierarchyError::Argument("no such community or finer level"));
        }
        let count = self.count(at)?;
        let mut up = array(memory, "ancestors", count as usize, |c| {
            u32::try_from(c).unwrap_or(u32::MAX)
        })?;
        for l in (level + 1..=at).rev() {
            let parents = self.parents_of(l, memory)?;
            par::for_each_chunk_mut(up.whole_mut(), GRAIN, |_, chunk| {
                for c in chunk {
                    *c = parents[*c as usize];
                }
            });
        }
        Ok((0..count)
            .filter(|&c| up[c as usize] == community)
            .collect())
    }

    /// The nodes of community `community` of `level`, increasing: the node set of
    /// `subgraph(community)`.
    ///
    /// # Errors
    ///
    /// As [`ancestors`](Self::ancestors) and [`membership`](Self::membership).
    pub fn members(
        &self,
        level: u32,
        community: u32,
        memory: &Memory,
    ) -> Result<NodeArray<u32>, HierarchyError> {
        if community >= self.count(level)? {
            return Err(HierarchyError::Argument("no such community"));
        }
        let mut size = [0_u32];
        self.typed::<u32>(&part(level, NODES))?
            .read(u64::from(community), &mut size)?;
        let m = self.membership(level, memory)?;
        let mut out = array(memory, "members", size[0] as usize, |_| 0_u32)?;
        let mut at = 0;
        for (v, _) in m.iter().enumerate().filter(|&(_, &c)| c == community) {
            *out.get_mut(at)
                .ok_or_else(|| invalid("a community holds more nodes than its count"))? =
                u32::try_from(v).unwrap_or(u32::MAX);
            at += 1;
        }
        if at != out.len() {
            return Err(invalid("a community holds fewer nodes than its count"));
        }
        Ok(out)
    }

    /// Calls `f` with the quotient graph of `level`, an adjacency over the level's
    /// communities with a loop at each that has an internal pair: its lists, and the weight
    /// of each entry, of the pairs between two communities or inside one. As
    /// [`StoredMap::read_siblings`](crate::map::StoredMap::read_siblings) reads the sibling
    /// graph.
    ///
    /// # Errors
    ///
    /// As [`count`](Self::count) and
    /// [`StoredMap::read_siblings`](crate::map::StoredMap::read_siblings).
    pub fn read_quotient<R>(
        &self,
        level: u32,
        memory: &Memory,
        window: usize,
        f: impl FnOnce(&Compressed<'_>, StoredWeights<'_>) -> Result<R, HierarchyError>,
    ) -> Result<R, HierarchyError>
    where
        S: Sync,
    {
        let count = self.count(level)?;
        let name = part(level, QUOTIENT);
        with_adjacency(self.file, &self.root, &name, count, (memory, window), f)
    }
}

/// The scale of the weights of the result of `record`; `None` when each pair weighed 1.
pub(crate) fn weight_scale(record: &Provenance) -> Result<Option<i32>, HierarchyError> {
    let given = |name: &str| record.parameters.get(name);
    if given(WEIGHT).is_none() {
        return Ok(None);
    }
    let scale = given(WEIGHT_SCALE).and_then(|s| s.parse().ok());
    match scale.filter(|s| SCALES.contains(s)) {
        Some(scale) => Ok(Some(scale)),
        None => Err(invalid("no scale of its weights in its record")),
    }
}

/// Part `name` of the result `root`, holding values of type `T`.
pub(crate) fn typed<'f, T: Value, S: ByteSource>(
    file: &'f Container<S>,
    root: &StoredResult<'f, S>,
    name: &str,
) -> Result<StoredResult<'f, S>, HierarchyError> {
    let p = file
        .result_part(root, name)?
        .ok_or_else(|| HierarchyError::Invalid(format!("the part {name} is missing")))?;
    if p.value_type() != T::TYPE {
        return Err(HierarchyError::Invalid(format!(
            "the part {name} holds values of another type"
        )));
    }
    Ok(p)
}

/// Part `name` of the result `root`, read whole into a column.
pub(crate) fn column<T: Value + Default + Send, S: ByteSource>(
    file: &Container<S>,
    root: &StoredResult<'_, S>,
    memory: &Memory,
    name: &str,
) -> Result<NodeArray<T>, HierarchyError> {
    let p = typed::<T, S>(file, root, name)?;
    let len = usize::try_from(p.len()).map_err(|_| invalid("a part too large"))?;
    let mut out = array(memory, "hierarchy part", len, |_| T::default())?;
    p.read(0, out.whole_mut())?;
    Ok(out)
}

/// Section `name` of a file held in memory, checked; `None` when the file has no such section
/// or is not in memory.
pub(crate) fn in_memory<'f, S: ByteSource>(
    file: &'f Container<S>,
    name: &str,
) -> Result<Option<&'f [u8]>, HierarchyError> {
    match file.find(name)? {
        Some(section) => Ok(section.in_memory()?),
        None => Ok(None),
    }
}

/// The sections of the adjacency stored as the parts `<name>.index`, `.data` and
/// `.events` of the result `root`, the last when it has one.
fn sections<'f, S: ByteSource>(
    file: &'f Container<S>,
    root: &StoredResult<'f, S>,
    name: &str,
) -> Result<(&'f Entry, &'f Entry, Option<&'f Entry>), HierarchyError> {
    let section = |suffix: &str, kind: Kind| -> Result<Option<&'f Entry>, HierarchyError> {
        let name = format!("{name}.{suffix}");
        match file.result_part_entry(root, &name) {
            Some(e) if e.kind != kind => Err(HierarchyError::Invalid(format!(
                "{name} is of kind {}",
                e.kind.code()
            ))),
            found => Ok(found),
        }
    };
    let missing = || invalid("an adjacency part is missing");
    Ok((
        section("index", Kind::RESULT_ADJACENCY_INDEX)?.ok_or_else(missing)?,
        section("data", Kind::RESULT_ADJACENCY_DATA)?.ok_or_else(missing)?,
        section("events", Kind::RESULT_ADJACENCY_EVENTS)?,
    ))
}

/// The index in the section `entry` of `file`, held in `memory`: of an adjacency over `count`
/// nodes, whose file has a section of events when `events`.
fn index_of<S: ByteSource>(
    file: &Container<S>,
    entry: &Entry,
    count: u32,
    events: bool,
    memory: &Memory,
) -> Result<AdjacencyIndex, HierarchyError> {
    let index = AdjacencyIndex::open(file.source(), entry, memory)?;
    if index.has_events() && !events {
        return Err(invalid("an adjacency part is missing"));
    }
    if index.nodes() != count {
        return Err(invalid("an adjacency of another size than its part"));
    }
    Ok(index)
}

/// The bytes of a section: where the file holds them in memory, or a copy.
enum Bytes<'f> {
    Lent(&'f [u8]),
    Read(NodeArray<u8>),
}

impl<'f> Bytes<'f> {
    fn of<S: ByteSource>(
        file: &'f Container<S>,
        section: &Entry,
        memory: &Memory,
    ) -> Result<Self, HierarchyError> {
        if let Some(bytes) = in_memory(file, &section.name)? {
            return Ok(Self::Lent(bytes));
        }
        let len = usize::try_from(section.len).map_err(|_| invalid("a part too large"))?;
        let mut out = array(memory, "adjacency part", len, |_| 0_u8)?;
        file.section(&section.name)?.read_at(0, out.whole_mut())?;
        Ok(Self::Read(out))
    }

    fn get(&self) -> &[u8] {
        match self {
            Self::Lent(bytes) => bytes,
            Self::Read(bytes) => bytes.whole(),
        }
    }
}

/// The most that parsed events hold: their section again, and 8 bytes for each 64 values, of which
/// each has a bit of its own in the section.
pub(crate) fn parsed_bytes(section: &Entry) -> u64 {
    section.len.saturating_mul(2)
}

/// The most that [`with_adjacency`] holds for the part `name`, and beside it the bytes of
/// its records.
pub(crate) fn adjacency_bytes<S: ByteSource>(
    file: &Container<S>,
    root: &StoredResult<'_, S>,
    name: &str,
) -> Result<(u64, u64), HierarchyError> {
    let (index, data, events) = sections(file, root, name)?;
    let events = events.map_or(0, |e| {
        let copy = match file.source().slice(e.offset..e.offset + e.len) {
            Some(_) => 0,
            None => e.len,
        };
        parsed_bytes(e).saturating_add(copy)
    });
    // The index is read into a buffer of its own, which starts at a page.
    let index = index.len.saturating_add(widen(SEGMENT_ALIGN) - 1);
    Ok((index.saturating_add(events), data.len))
}

/// Calls `f` with the lists of the adjacency stored as the part `name` of the result
/// `root` over `count` nodes, and their weights, whatever holds the file: lists in memory
/// are decoded in place, others are read in windows of `window` bytes. The index and the
/// weights are held in `memory` meanwhile.
pub(crate) fn with_adjacency<S: ByteSource + Sync, R>(
    file: &Container<S>,
    root: &StoredResult<'_, S>,
    name: &str,
    count: u32,
    (memory, window): (&Memory, usize),
    f: impl FnOnce(&Compressed<'_>, StoredWeights<'_>) -> Result<R, HierarchyError>,
) -> Result<R, HierarchyError> {
    let beyond = beyond(&root.provenance().parameters);
    let (index, data, events) = sections(file, root, name)?;
    let index = index_of(file, index, count, events.is_some(), memory)?;
    let data = file.section(&data.name)?;
    let lists = Compressed::streamed(&index, data.data_part(), window)?;
    let Some(events) = events else {
        let events = None;
        return f(&lists, StoredWeights { events, beyond });
    };
    let _held = memory
        .reserve("parsed events", MemoryKind::Anonymous, parsed_bytes(events))
        .map_err(Error::from)?;
    let bytes = Bytes::of(file, events, memory)?;
    let events = AdjacencyEvents::parse(bytes.get(), &index)?;
    events.check()?;
    let events = Some(&events);
    f(&lists, StoredWeights { events, beyond })
}

/// Checks that each row of a `table` that was read has a volume of twice its internal weight or
/// more, as [`CommunityTable::cut`] needs.
pub(crate) fn inside_its_volume(table: &CommunityTable) -> Result<(), HierarchyError> {
    let mut rows = table.internal.iter().zip(table.volume.iter());
    if rows.any(|(&l, &s)| l.checked_mul(2).is_none_or(|l| l > s)) {
        return Err(invalid("an internal weight above half its volume"));
    }
    Ok(())
}

fn invalid(what: &str) -> HierarchyError {
    HierarchyError::Invalid(what.to_owned())
}

/// Checks that every value of `values` is below `count`.
fn below(values: &[u32], count: u32, what: &str) -> Result<(), HierarchyError> {
    if values.iter().any(|&c| c >= count) {
        return Err(HierarchyError::Invalid(format!(
            "{what} beyond the communities of its level"
        )));
    }
    Ok(())
}
