// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`store`]: a [`Communities`] result into the graph file, level by level.

use std::cmp::Reverse;
use std::num::NonZeroUsize;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::Relaxed;

use everygraph_core::{ByteSink, Memory, MemoryKind, NodeArray, par};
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
use crate::aggregate::{DenseRef, Quotient, quotient};
use crate::array::{GRAIN, Whole, array};
use crate::level::{Strengths, Weights};
use crate::quality::{CommunityTable, skewed, tally};
use crate::weights::{EdgeWeights, Scaled, scaled};

/// Entries of a quotient encoded at a time, about: the window's buffers hold about 30
/// bytes per entry.
const WINDOW: u64 = 1 << 21;

/// One level, finest first: the map from the level below and its numbering.
struct Level<'c> {
    parts: DenseRef<'c>,
    /// Input nodes in each community.
    size: NodeArray<u32>,
    /// The community of each new id, and the new id of each community.
    old_of: NodeArray<u32>,
    new_of: NodeArray<u32>,
}

/// Stores the hierarchy of `communities`, found on `source` (the graph of the file the
/// writer holds, as Leiden read it), as the result of `key` with the record `about`;
/// a hierarchy stored under `key` is replaced. Nothing is stored until the writer
/// commits.
///
/// The levels are those of `communities` when they compose to its membership, and the
/// membership alone otherwise (after prolongation). Each level is checked as it is
/// written: its table from the level below equals its quotient's under singletons.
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
    let maps = levels_of(source.nodes(), communities);
    store_levels(writer, key, about, source, memory, settings, &maps)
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
    (source, weights): (&G, EdgeWeights<'_>),
    memory: &Memory,
    settings: Settings,
    communities: &Communities,
) -> Result<(), HierarchyError> {
    let w = scaled(source, weights)?;
    found_with(w.scale, communities)?;
    let about = weighed(writer, key, about, &w)?;
    let maps = levels_of(source.nodes(), communities);
    let run = StoreInput {
        source,
        w: w.w,
        memory,
        settings,
        window: WINDOW,
    };
    store_with(writer, key, &about, &run, &maps)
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

/// [`store`] for any nested partitions: `maps[0]` is the community of each node of
/// `source` at the finest level, and each next map the community of each community of
/// the level before, every one numbered by smallest node (each value at most one more
/// than the largest before it). So `maps.last()` is the partition, level 1.
///
/// # Errors
///
/// As [`store`]; [`HierarchyError::Invalid`] for no map; [`HierarchyError::Argument`] for a
/// `key` that names a weight.
pub fn store_levels<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    source: &G,
    memory: &Memory,
    settings: Settings,
    maps: &[&[u32]],
) -> Result<(), HierarchyError> {
    let w = scaled(source, EdgeWeights::Unit)?;
    let about = &weighed(writer, key, about, &w)?;
    let run = StoreInput {
        source,
        w: w.w,
        memory,
        settings,
        window: WINDOW,
    };
    store_with(writer, key, about, &run, maps)
}

/// The graph a hierarchy is stored from, and how.
pub(crate) struct StoreInput<'a, G> {
    pub(crate) source: &'a G,
    pub(crate) w: Weights<'a>,
    pub(crate) memory: &'a Memory,
    pub(crate) settings: Settings,
    /// Entries of a quotient encoded at a time, about.
    pub(crate) window: u64,
}

/// [`store_levels`] with the encoding window of `run`.
pub(crate) fn store_with<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    run: &StoreInput<'_, G>,
    maps: &[&[u32]],
) -> Result<(), HierarchyError> {
    let n = run.source.nodes();
    if maps.is_empty() {
        return Err(HierarchyError::Invalid("communities: no level".into()));
    }
    let levels = numbered(run.memory, &chain(n, maps)?)?;
    let written = write_levels(writer, key, about, run, &levels);
    if written.is_err() {
        writer.poison();
    }
    written
}

/// Every level, from the finest.
fn write_levels<G: Source, K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    run: &StoreInput<'_, G>,
    levels: &[Level<'_>],
) -> Result<(), HierarchyError> {
    let (n, memory, settings) = (run.source.nodes(), run.memory, run.settings);
    let top = u32::try_from(levels.len())
        .map_err(|_| HierarchyError::Invalid("communities: too many levels".into()))?;
    writer.add_result(key, about, &[u64::from(top), u64::from(n)])?;
    let first = &levels[0];
    writer.add_result_part(
        key,
        MEMBERSHIP,
        first.parts.map.iter().map(|&c| first.new_of[c as usize]),
    )?;
    let mut below: Option<(Quotient, Option<Strengths>)> = None;
    let mut total = None;
    for ((j, at), level) in levels.iter().enumerate().zip((1..=top).rev()) {
        let (q, mut k, mut table) = match &below {
            None => EdgeMap::with(run.source, memory, settings, |plan| {
                let k = skewed(&plan, memory, run.w)?;
                aggregate(&plan, memory, run.w, k.as_ref(), at.parts)
            }),
            Some((b, k)) => {
                let csr = b.csr()?;
                EdgeMap::with(&csr, memory, settings, |plan| {
                    aggregate(&plan, memory, b.weights(), k.as_ref(), at.parts)
                })
            }
        }?;
        drop(below.take());
        let volume: u64 = table.volume.iter().sum();
        let finest = *total.get_or_insert(volume);
        if finest != volume {
            return Err(HierarchyError::Invalid(format!(
                "conservation: level {level} has volume {volume}, the finest {finest}"
            )));
        }
        write_level(writer, key, level, at, levels.get(j + 1), &table)?;
        write_quotient(writer, key, run, level, &q, at, &table)?;
        // The skews of this level's communities are those of the next one's nodes.
        k.skew = table.skew.take();
        let k = k.skew.is_some().then_some(k);
        below = Some((q, k));
    }
    Ok(())
}

/// The levels of `c`, finest first: its levels when they compose to its membership,
/// else the membership alone.
fn levels_of(n: u32, c: &Communities) -> Vec<&[u32]> {
    let composes = !c.levels.is_empty()
        && c.levels[0].len() == n as usize
        && par::map_ranges(n as usize, GRAIN, |r| {
            r.into_iter().all(|v| {
                let up = c
                    .levels
                    .iter()
                    .try_fold(u32::try_from(v).expect("a node"), |x, l| {
                        l.get(x as usize).copied()
                    });
                up == c.membership.get(v).copied()
            })
        })
        .into_iter()
        .all(|ok| ok);
    if composes {
        c.levels.iter().map(Whole::whole).collect()
    } else {
        vec![c.membership.whole()]
    }
}

/// The maps of the levels, finest first, checked: each a partition of the level below
/// numbered by smallest node.
fn chain<'c>(n: u32, maps: &[&'c [u32]]) -> Result<Vec<DenseRef<'c>>, HierarchyError> {
    let mut len = n as usize;
    let mut out = Vec::new();
    for &map in maps {
        if map.len() != len {
            return Err(HierarchyError::Invalid(
                "communities: a level is not one value per node of the level below".into(),
            ));
        }
        let mut next = 0_u32;
        for &x in par::watched(map) {
            if x > next {
                return Err(HierarchyError::Invalid(
                    "communities: a level is not numbered by smallest node".into(),
                ));
            }
            next = next.max(x + 1);
        }
        out.push(DenseRef { map, count: next });
        len = next as usize;
    }
    Ok(out)
}

/// The node counts and the numbering of every level: by decreasing node count, then by
/// smallest node. Numbering by smallest node orders the communities of a level as their
/// smallest input nodes, so the old number breaks ties.
fn numbered<'c>(memory: &Memory, maps: &[DenseRef<'c>]) -> Result<Vec<Level<'c>>, HierarchyError> {
    let mut levels: Vec<Level<'c>> = Vec::new();
    for &parts in maps {
        let count = parts.count as usize;
        let mut size = array(memory, "community nodes", count, |_| 0_u32)?;
        let sizes = AtomicU32::from_mut_slice(size.whole_mut());
        let below = levels.last().map(|l| l.size.whole());
        par::for_each_range(parts.map.len(), GRAIN, |r| {
            for x in r {
                let s = below.map_or(1, |b| b[x]);
                sizes[parts.map[x] as usize].fetch_add(s, Relaxed);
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
        levels.push(Level {
            parts,
            size,
            old_of,
            new_of,
        });
    }
    Ok(levels)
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
    at: &Level<'_>,
    up: Option<&Level<'_>>,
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
            at.old_of
                .iter()
                .map(|r| up.new_of[up.parts.map[old(r)] as usize]),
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

/// Rows `rows` of the quotient in the new numbering, each sorted by neighbour. An entry has
/// `beyond` events more than its weight.
fn encode(
    memory: &Memory,
    (q, beyond): (&Quotient, u64),
    at: &Level<'_>,
    rows: std::ops::Range<usize>,
) -> Result<Piece, HierarchyError> {
    let first = u32::try_from(rows.start).expect("a community");
    let mut piece = Piece {
        lists: ListWriter::new(memory, first)?,
        data: Vec::new(),
        events: Vec::new(),
    };
    let mut row = Vec::new();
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
    at: &Level<'_>,
    table: &CommunityTable,
) -> Result<(), HierarchyError> {
    let (memory, window) = (run.memory, run.window);
    let count = at.parts.count;
    let entries = q.targets.len() as u64;
    let beyond = beyond(key.parameters());
    let weight = table.volume.iter().sum::<u64>() - table.internal.iter().sum::<u64>();
    let events = weight + beyond * entries;
    let mut lists = ListWriter::new(memory, 0)?;
    lists.reserve(count, 0)?;
    let mut data = writer.begin_result_part(
        key,
        &part(level, &format!("{QUOTIENT}.data")),
        Kind::RESULT_ADJACENCY_DATA,
    )?;
    let degree = |r: usize| {
        let c = at.old_of[r] as usize;
        q.offsets[c + 1] - q.offsets[c]
    };
    let mut failed = None;
    let mut next = 0_usize;
    let mut pending = Vec::new().into_iter();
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
            while next < count as usize && (next == start || size < window) {
                size += degree(next);
                next += 1;
            }
            let bytes = size * (16 + 8) + list_bytes_bound(size);
            drop(held.take());
            let mut step = || -> Result<Vec<u64>, HierarchyError> {
                held = Some(
                    memory
                        .reserve("quotient window", MemoryKind::Anonymous, bytes)
                        .map_err(Error::from)?,
                );
                let grain = NonZeroUsize::new((next - start).div_ceil(64)).expect("a row");
                let pieces = par::map_ranges(next - start, grain, |r| {
                    encode(memory, (q, beyond), at, start + r.start..start + r.end)
                });
                let mut out = Vec::new();
                for piece in pieces {
                    let piece = piece?;
                    lists.append(piece.lists, &piece.data, |bytes| {
                        data.write(bytes).map_err(HierarchyError::from)
                    })?;
                    out.extend(piece.events);
                }
                Ok(out)
            };
            match step() {
                Ok(w) => pending = w.into_iter(),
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
