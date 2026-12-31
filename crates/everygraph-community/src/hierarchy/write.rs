// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`store`]: a [`Communities`] result into the graph file, level by level.

use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{ByteSink, Memory, MemoryKind, NodeArray, par, widen};
use everygraph_format::adjacency::{
    ListWriter, encode_events, events_section_bytes, list_bytes_bound,
};
use everygraph_format::columns::SectionNames;
use everygraph_format::container::{Kind, Provenance, ResultKey, Writer};
use everygraph_kernels::edge_map::{EdgeMap, Error, Settings, Source};

use super::graph::PAIR;
use super::{
    HierarchyError, INTERNAL, MEMBERSHIP, NODES, PARENT, PairWeight, QUOTIENT, SKEW, VOLUME,
    WEIGHT, WEIGHT_SCALE, beyond, directed, part,
};
use crate::Communities;
use crate::aggregate::{DenseRef, Quotient, ix, quotient};
use crate::array::{GRAIN, Whole, array};
use crate::level::{Strengths, Weights};
use crate::levels::Levels;
use crate::quality::{CommunityTable, skewed, tally};
use crate::weights::{EdgeWeights, Scaled, scaled};

/// The most entries of a quotient graph that are encoded at a time, but for a longer row.
const WINDOW: u64 = 1 << 21;
/// The most parts that a window is encoded in, and the fewest entries that make another one.
const PIECES: u64 = 64;
const PIECE: u64 = 1 << 12;

/// The entries of a quotient graph of `nodes` nodes and `entries` entries that are encoded at a
/// time: a 16th of them, from 2^14 to [`WINDOW`], and never less than a row can have.
pub(crate) fn window_of(nodes: u64, entries: u64) -> u64 {
    let part = (entries / 16).clamp(1 << 14, WINDOW);
    entries.min(part.max(nodes))
}

/// The parts of a window of `entries` entries.
fn pieces(entries: u64) -> u64 {
    PIECES.min(1 + entries / PIECE)
}

/// The most that the buffers of a window of `entries` entries hold: of each entry its events (8),
/// its bytes, and while its row is sorted its neighbour and its weight (16). The bytes of the parts
/// are rounded each on its own.
fn window_bytes(entries: u64) -> u64 {
    24 * entries + list_bytes_bound(entries) + 8 * pieces(entries)
}

/// The most that [`write_quotient`] holds for a quotient graph of `nodes` nodes and `entries`
/// entries whose weights add up to `total` at the most: the lines of its index; the list of its
/// weights, and its bytes; and a window with the lines of each of its parts. The index is made of
/// its lines after the last window, and takes less than that.
pub(crate) fn writing_bytes(nodes: u32, entries: u64, total: u64) -> u64 {
    let window = window_of(nodes.into(), entries);
    let index = ListWriter::bytes_for(nodes, entries);
    let lines = ListWriter::bytes_for(nodes, window);
    let lines = lines + pieces(window) * ListWriter::bytes_for(1, 0);
    // Of fewer entries or a smaller total the two parts of the list can round to a word more.
    let events = events_section_bytes(entries, total.saturating_add(entries));
    let events = events.map_or(u64::MAX / 4, |bytes| bytes + 16);
    index + 2 * events + window_bytes(window) + lines
}

/// One level: the community of each community of the level below, and its numbering.
struct Level {
    map: NodeArray<u32>,
    /// Input nodes in each community.
    size: NodeArray<u32>,
    /// The community of each new id, and the new id of each community.
    old_of: NodeArray<u32>,
    new_of: NodeArray<u32>,
}

impl Level {
    /// Level `at` of `levels`, whose communities of the level below have `below` input nodes; one
    /// each where that is the graph. They are numbered by decreasing node count, then by smallest
    /// node: as `levels` numbers them, so the old number breaks ties.
    fn new(
        levels: &Levels,
        at: usize,
        below: Option<&[u32]>,
        memory: &Memory,
    ) -> Result<Self, Error> {
        let map = levels.map(at, memory)?;
        let count = levels.groups(at) as usize;
        let mut size = array(memory, "community nodes", count, |_| 0_u32)?;
        let sizes = AtomicU32::from_mut_slice(size.whole_mut());
        let of = map.whole();
        par::for_each_range(of.len(), GRAIN, |r| {
            for x in r {
                let s = below.map_or(1, |b| b[x]);
                sizes[of[x] as usize].fetch_add(s, Relaxed);
            }
        });
        let mut old_of = array(memory, "community order", count, |c| {
            u32::try_from(c).expect("a community")
        })?;
        old_of
            .whole_mut()
            .sort_unstable_by_key(|&c| (Reverse(size[c as usize]), c));
        let mut new_of = array(memory, "community numbers", count, |_| 0_u32)?;
        for (r, &c) in par::watched(old_of.iter().enumerate()) {
            new_of[c as usize] = u32::try_from(r).expect("a community");
        }
        Ok(Self {
            map,
            size,
            old_of,
            new_of,
        })
    }

    fn parts(&self) -> DenseRef<'_> {
        DenseRef {
            map: self.map.whole(),
            count: u32::try_from(self.size.len()).expect("communities"),
        }
    }
}

/// Stores the hierarchy of `communities`, found on `source` (the graph of the file the
/// writer holds, as Leiden read it), as the result of `key` with the record `about`;
/// a hierarchy stored under `key` is replaced. Nothing is stored until the writer
/// commits.
///
/// Each level is checked as it is written: its table from the level below equals its quotient's
/// under singletons.
///
/// # Errors
///
/// [`HierarchyError::Invalid`] for communities that are not a partition of `source`
/// numbered by smallest node, or a conservation check that fails; the errors of the
/// source, the budget and the writer. An error found before the result is added
/// (while the communities are checked and numbered) leaves the writer as it was. Any
/// error from adding the result on poisons it ([`Writer::poison`]), even one found
/// before a byte is written (a `key` of another graph), so that no commit can make a
/// result with missing parts, and the file keeps reading as its last commit, a
/// hierarchy stored before included.
pub fn store<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    source: &G,
    memory: &Memory,
    settings: Settings,
    communities: &Communities,
) -> Result<(), HierarchyError> {
    found_with(None, communities)?;
    let levels = &communities.levels;
    store_levels(writer, key, about, source, memory, settings, levels)
}

/// Whether `communities` were found with weights of this scale.
fn found_with(scale: Option<i32>, communities: &Communities) -> Result<(), HierarchyError> {
    if scale == communities.weight_scale {
        return Ok(());
    }
    Err(HierarchyError::Invalid(
        "communities: found with other weights".into(),
    ))
}

/// [`store`] of communities that [`leiden_weighted`](crate::leiden_weighted) found on
/// `source` with `weights`, as the result of `key` ([`weighted_key`](super::weighted_key)):
/// with [`EdgeWeights::Directed`] for a run that read directions, and with the weight of
/// each pair, its two arcs together, for one that did not. `about` names the column that
/// the weights came from as an input ([`PairWeight::input`](super::PairWeight::input)).
///
/// # Errors
///
/// As [`store`]; [`HierarchyError::Argument`] for a `key` or an `about` that does not name
/// `weights`; [`HierarchyError::Invalid`] for communities of other weights.
pub fn store_weighted<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    graph: (&G, EdgeWeights<'_>),
    memory: &Memory,
    settings: Settings,
    communities: &Communities,
) -> Result<(), HierarchyError> {
    let memory = (memory, memory);
    store_in(writer, key, about, graph, memory, settings, communities)
}

/// [`store_weighted`], whose arrays are in `memory` and the buffers of its readers in `outer`.
pub(crate) fn store_in<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    (source, weights): (&G, EdgeWeights<'_>),
    (memory, outer): (&Memory, &Memory),
    settings: Settings,
    communities: &Communities,
) -> Result<(), HierarchyError> {
    let w = scaled(source, weights)?;
    found_with(w.scale, communities)?;
    let about = weighed(writer, key, about, &w)?;
    let run = StoreInput {
        source,
        w: w.w,
        memory,
        outer,
        settings,
        window: window_of,
    };
    store_with(writer, key, &about, &run, &communities.levels)
}

/// `about`, the record of the result of `key` made with the weights `w` of the graph of
/// `writer`, with their scale.
pub(crate) fn weighed<K: ByteSink>(
    writer: &Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    w: &Scaled<'_>,
) -> Result<Provenance, HierarchyError> {
    let refused = |what| Err(HierarchyError::Argument(what));
    let parameters = key.parameters();
    let named = parameters.get(WEIGHT).map(|w| PairWeight::parse(w));
    let mut about = about.clone();
    let Some(scale) = w.scale else {
        return match named {
            None => Ok(about),
            Some(_) => refused("a key that names a weight, where each pair weighs 1"),
        };
    };
    let Some(Some(weight)) = named else {
        return refused("a key that does not name the weight of the pairs");
    };
    if directed(parameters) != matches!(w.w, Weights::Directed { .. }) {
        return refused("a key and weights of which one alone has directions");
    }
    let graph = writer.graph_record()?.unwrap_or_default();
    if let Some(name) = weight.column(&graph) {
        let section = SectionNames::new(PAIR, name).column;
        if !about.inputs.iter().any(|i| i.name == section) {
            return refused("a record that does not name the column of the weights");
        }
    }
    (about.parameters).insert(WEIGHT_SCALE.to_owned(), scale.to_string());
    Ok(about)
}

/// [`store`] for any nested partitions of the nodes of `source`. The last of `levels` is the
/// partition, level 1.
///
/// # Errors
///
/// As [`store`]; [`HierarchyError::Invalid`] for no level, and for those of another graph;
/// [`HierarchyError::Argument`] for a `key` that names a weight.
pub fn store_levels<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    source: &G,
    memory: &Memory,
    settings: Settings,
    levels: &Levels,
) -> Result<(), HierarchyError> {
    let w = scaled(source, EdgeWeights::Unit)?;
    let about = &weighed(writer, key, about, &w)?;
    let run = StoreInput {
        source,
        w: w.w,
        memory,
        outer: memory,
        settings,
        window: window_of,
    };
    store_with(writer, key, about, &run, levels)
}

/// The graph a hierarchy is stored from, and how.
pub(crate) struct StoreInput<'a, G> {
    pub(crate) source: &'a G,
    pub(crate) w: Weights<'a>,
    /// What its arrays are taken from.
    pub(crate) memory: &'a Memory,
    /// What the buffers of its readers are taken from.
    pub(crate) outer: &'a Memory,
    pub(crate) settings: Settings,
    /// The entries encoded at a time of a quotient graph of so many nodes and entries, but for a
    /// longer row.
    pub(crate) window: fn(u64, u64) -> u64,
}

/// [`store_levels`] with the encoding window of `run`.
pub(crate) fn store_with<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    run: &StoreInput<'_, G>,
    levels: &Levels,
) -> Result<(), HierarchyError> {
    if levels.is_empty() {
        return Err(HierarchyError::Invalid("communities: no level".into()));
    }
    let finest = Level::new(levels, 0, None, run.memory)?;
    if finest.map.len() != run.source.nodes() as usize {
        return Err(HierarchyError::Invalid(
            "communities: a level is not one value per node of the level below".into(),
        ));
    }
    let written = write_levels(writer, key, about, run, levels, finest);
    if written.is_err() {
        writer.poison();
    }
    written
}

/// Every level, from the finest, `at`: two at a time are in memory.
fn write_levels<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    run: &StoreInput<'_, G>,
    levels: &Levels,
    mut at: Level,
) -> Result<(), HierarchyError> {
    let (n, memory, settings) = (run.source.nodes(), run.memory, run.settings);
    let top = u32::try_from(levels.len())
        .map_err(|_| HierarchyError::Invalid("communities: too many levels".into()))?;
    writer.add_result(key, about, &[u64::from(top), u64::from(n)])?;
    writer.add_result_part(
        key,
        MEMBERSHIP,
        at.map.iter().map(|&c| at.new_of[c as usize]),
    )?;
    let mut below: Option<(Quotient, Option<Strengths>)> = None;
    let mut total = None;
    for (above, level) in (1..).zip((1..=top).rev()) {
        let (q, k, mut table) = match &below {
            None => EdgeMap::with(run.source, run.outer, settings, |plan| {
                let k = skewed(&plan, memory, run.w)?;
                aggregate(&plan, memory, run.w, k.as_ref(), at.parts())
            }),
            Some((b, k)) => {
                let csr = b.csr()?;
                EdgeMap::with(&csr, run.outer, settings, |plan| {
                    aggregate(&plan, memory, b.weights(), k.as_ref(), at.parts())
                })
            }
        }?;
        drop(below.take());
        // Only a level that has skews needs the strengths of its graph.
        let k = table.skew.is_some().then_some(k);
        let volume: u64 = table.volume.iter().sum();
        let finest = *total.get_or_insert(volume);
        if finest != volume {
            return Err(HierarchyError::Invalid(format!(
                "conservation: level {level} has volume {volume}, the finest {finest}"
            )));
        }
        let up = (above < levels.len())
            .then(|| Level::new(levels, above, Some(at.size.whole()), memory))
            .transpose()?;
        write_level(writer, key, level, &at, up.as_ref(), &table)?;
        write_quotient(writer, key, run, level, &q, &at, &table)?;
        // The skews of this level's communities are those of the next one's nodes.
        let skew = table.skew.take();
        below = Some((q, k.map(|k| Strengths { skew, ..k })));
        let Some(up) = up else { break };
        at = up;
    }
    Ok(())
}

/// The quotient graph of `parts` and its table, checked against each other: the
/// volume and the internal weight of every community, by two separate passes. With `k`,
/// the table has the sums of its skews.
fn aggregate<S: Source>(
    plan: &EdgeMap<'_, '_, S>,
    memory: &Memory,
    w: Weights<'_>,
    k: Option<&Strengths>,
    parts: DenseRef<'_>,
) -> Result<(Quotient, Strengths, CommunityTable), Error> {
    let table = tally(plan, memory, w, k, None, parts.map, parts.count)?;
    let (q, k) = quotient(plan, memory, w, parts)?;
    let agree = par::map_ranges(parts.count as usize, GRAIN, |r| {
        r.into_iter().all(|c| {
            let inside = q.row(c).find(|&(t, _)| t as usize == c);
            let inside = inside.map_or(0, |(_, x)| x);
            k.of[c] == table.volume[c] && inside == 2 * table.internal[c]
        })
    });
    if !agree.into_iter().all(|ok| ok) {
        return Err(Error::Invalid(
            "conservation: a quotient row does not hold its community's volume and internal weight",
        ));
    }
    Ok((q, k, table))
}

/// The table parts of a level, in its new numbering, and its parents one level up.
fn write_level<K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    level: u32,
    at: &Level,
    up: Option<&Level>,
    table: &CommunityTable,
) -> Result<(), HierarchyError> {
    let old = |r: &u32| *r as usize;
    writer.add_result_part(
        key,
        &part(level, NODES),
        at.old_of.iter().map(|r| at.size[old(r)]),
    )?;
    writer.add_result_part(
        key,
        &part(level, INTERNAL),
        at.old_of.iter().map(|r| table.internal[old(r)]),
    )?;
    writer.add_result_part(
        key,
        &part(level, VOLUME),
        at.old_of.iter().map(|r| table.volume[old(r)]),
    )?;
    if let Some(skew) = &table.skew {
        writer.add_result_part(
            key,
            &part(level, SKEW),
            at.old_of.iter().map(|r| skew[old(r)].cast_unsigned()),
        )?;
    }
    if let Some(up) = up {
        writer.add_result_part(
            key,
            &part(level, PARENT),
            at.old_of.iter().map(|r| up.new_of[up.map[old(r)] as usize]),
        )?;
    }
    Ok(())
}

/// Some rows of a window, encoded.
struct Piece {
    lists: ListWriter,
    /// What `lists` gave: bytes of the data part.
    data: Vec<u8>,
    /// The events of each entry, which give its weight: `A`, and half of it on the diagonal.
    events: Vec<u64>,
}

/// An empty vector with room for `len` elements, which the window has reserved: it never grows.
fn sized<T: Default>(len: u64) -> Vec<T> {
    let mut out: Vec<T> = (0..ix(len)).map(|_| T::default()).collect();
    out.clear();
    out
}

/// Rows `rows` of the quotient in the new numbering, each sorted by neighbour. An entry has
/// `beyond` events more than its weight. No buffer of it grows ([`window_bytes`]).
fn encode(
    memory: &Memory,
    (q, beyond): (&Quotient, u64),
    at: &Level,
    rows: std::ops::Range<usize>,
) -> Result<Piece, HierarchyError> {
    let id = |r: usize| u32::try_from(r).expect("a community");
    let degrees = rows.clone().map(|r| q.degree(at.old_of[r]));
    let (entries, longest) = degrees.fold((0, 0), |(sum, most), d| (sum + d, d.max(most)));
    let mut piece = Piece {
        lists: ListWriter::new(memory, id(rows.start))?,
        data: sized(list_bytes_bound(entries)),
        events: sized(entries),
    };
    (piece.lists).reserve(id(rows.len()), entries)?;
    let mut row = sized(longest);
    for r in rows {
        let c = at.old_of[r] as usize;
        row.clear();
        row.extend(q.row(c).map(|(t, x)| {
            let t = at.new_of[t as usize];
            (t, if t as usize == r { x / 2 } else { x })
        }));
        row.sort_unstable_by_key(|&(t, _)| t);
        let list = row.iter().map(|&(t, _)| t);
        piece.lists.push(list, &mut piece.data)?;
        piece.events.extend(row.iter().map(|&(_, x)| x + beyond));
    }
    Ok(piece)
}

/// The quotient graph of a level as a compressed adjacency in its new numbering: the
/// data streamed to the file a window at a time, then the index and the events.
fn write_quotient<G, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    run: &StoreInput<'_, G>,
    level: u32,
    q: &Quotient,
    at: &Level,
    table: &CommunityTable,
) -> Result<(), HierarchyError> {
    let memory = run.memory;
    let count = at.parts().count;
    let entries = widen(q.targets.len());
    let window = (run.window)(count.into(), entries);
    let beyond = beyond(key.parameters());
    let weight = table.volume.iter().sum::<u64>() - table.internal.iter().sum::<u64>();
    let events = weight + beyond * entries;
    let mut lists = ListWriter::new(memory, 0)?;
    lists.reserve(count, entries)?;
    let mut data = writer.begin_result_part(
        key,
        &part(level, &format!("{QUOTIENT}.data")),
        Kind::RESULT_ADJACENCY_DATA,
    )?;
    let degree = |r: usize| q.degree(at.old_of[r]);
    let mut failed = None;
    let mut next = 0_usize;
    let mut pending = Vec::new().into_iter().flatten();
    // Pays for the window's buffers until its events have been taken.
    let mut held = None;
    let weights = std::iter::from_fn(|| {
        loop {
            if let Some(x) = pending.next() {
                return Some(x);
            }
            if next == count as usize || failed.is_some() {
                return None;
            }
            let start = next;
            let mut size = 0;
            while next < count as usize && (next == start || size + degree(next) <= window) {
                size += degree(next);
                next += 1;
            }
            drop(held.take());
            let mut step = || -> Result<Vec<Vec<u64>>, HierarchyError> {
                held = Some(
                    memory
                        .reserve("quotient window", MemoryKind::Anonymous, window_bytes(size))
                        .map_err(Error::from)?,
                );
                let grain = (next - start).div_ceil(ix(pieces(size)));
                let grain = NonZeroUsize::new(grain).expect("a row");
                let pieces = par::map_ranges(next - start, grain, |r| {
                    encode(memory, (q, beyond), at, start + r.start..start + r.end)
                });
                let mut out = Vec::new();
                for piece in pieces {
                    let piece = piece?;
                    lists.append(piece.lists, &piece.data, |bytes| {
                        data.write(bytes).map_err(HierarchyError::from)
                    })?;
                    out.push(piece.events);
                }
                Ok(out)
            };
            match step() {
                Ok(w) => pending = w.into_iter().flatten(),
                Err(e) => failed = Some(e),
            }
        }
    });
    let mut events_held = None;
    let events_bytes = if events > entries {
        let bytes = events_section_bytes(entries, events)
            .ok_or_else(|| HierarchyError::Invalid("a quotient too large".into()))?;
        // The sequence, then its bytes beside it, as `encode_events` builds them.
        let reserved = memory
            .reserve(
                "quotient events",
                MemoryKind::Anonymous,
                bytes.saturating_mul(2),
            )
            .map_err(Error::from);
        let reserved = events_held.insert(reserved?);
        let section = encode_events(entries, events, weights);
        reserved.shrink(bytes);
        section.map(Some)
    } else {
        weights.for_each(drop);
        Ok(None)
    };
    if let Some(e) = failed {
        return Err(e);
    }
    let events_bytes = events_bytes?;
    drop(held);
    let mut last = Vec::new();
    let index = lists.finish(events_bytes.is_some(), &mut last)?;
    data.write(&last)?;
    data.finish()?;
    let name = |suffix: &str| part(level, &format!("{QUOTIENT}.{suffix}"));
    let mut section =
        writer.begin_result_part(key, &name("index"), Kind::RESULT_ADJACENCY_INDEX)?;
    section.write(index.as_bytes())?;
    section.finish()?;
    if let Some(bytes) = events_bytes {
        let mut section =
            writer.begin_result_part(key, &name("events"), Kind::RESULT_ADJACENCY_EVENTS)?;
        section.write(&bytes)?;
        section.finish()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::{Budget, MemorySource};
    use everygraph_kernels::edge_map::Raw;

    use super::*;
    use crate::Options;
    use crate::recorded::cliques;

    /// Kills a window that is always the whole graph, and one that a row does not fit in.
    #[test]
    fn a_window_is_a_part_of_a_large_graph() {
        let of = [
            (1_000, 1 << 10),
            (1_000, 1 << 20),
            (100_000, 1 << 20),
            (1_000, 1 << 30),
        ];
        let windows = of.map(|(nodes, entries)| window_of(nodes, entries));
        assert_eq!(windows, [1 << 10, 1 << 16, 100_000, 1 << 21]);
    }

    /// The writing of a quotient graph takes what [`writing_bytes`] says, and no less than nine
    /// tenths of it: on one with many entries, where most is held in a window, and on one with many
    /// nodes and one pair, where it is in lines of the index. Kills a term that is missing, one
    /// that is counted twice, and a window that is not the one of the plan.
    #[test]
    fn the_writing_of_a_quotient_graph_takes_what_its_plan_says() {
        let free = Memory::unlimited();
        let mut one_pair: Vec<u32> = (0..200_000).map(|_| 1).collect();
        one_pair[0] = 2;
        for (offsets, targets) in [cliques(&[700, 600], 2, 5), cliques(&one_pair, 0, 5)] {
            let csr = Raw::new(&offsets, &targets).unwrap();
            let (n, entries) = (csr.nodes(), csr.entries());
            // They add up to nearly 2^62, which the plan takes for any weights.
            let weights: Vec<f64> = targets.iter().map(|_| 1.99).collect();
            let w = scaled(&csr, EdgeWeights::Pairs(&weights)).unwrap().w;
            let mut levels = Levels::new(n, &free).unwrap();
            let alone: Vec<u32> = (0..n).collect();
            levels.push(&alone).unwrap();
            let at = Level::new(&levels, 0, None, &free).unwrap();
            let settings = Settings::default();
            let made = EdgeMap::with(&csr, &free, settings, |plan| {
                aggregate(&plan, &free, w, None, at.parts())
            });
            let (q, _, table) = made.unwrap();

            let mut writer = Writer::create(MemorySource::new(Vec::new())).unwrap();
            let graph = writer.graph_identity().unwrap();
            let key = super::super::key(graph, &Options::default()).unwrap();
            let about = Provenance::default();
            writer.add_result(&key, &about, &[1_u64, n.into()]).unwrap();
            let budget = Arc::new(Budget::unlimited());
            let run = StoreInput {
                source: &csr,
                w,
                memory: &Memory::from(Arc::clone(&budget)),
                outer: &free,
                settings,
                window: window_of,
            };
            write_quotient(&mut writer, &key, &run, 1, &q, &at, &table).unwrap();
            let (held, most) = (budget.peak(), writing_bytes(n, entries, 1 << 62));
            assert!(
                held <= most && held * 10 >= most * 9,
                "{n} nodes: {held} of {most}"
            );
        }
    }
}
