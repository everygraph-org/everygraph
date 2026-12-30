// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The names that a column of text gives to the regions (§ 5.3): the most common value among the
//! nodes of each, from a stored summary of the map tree (`docs/spec/eg-communities.md` § 8).

use everygraph_community::map::summary::{self, By, Kept, Summary};
use everygraph_core::{ByteSink, ByteSource, Memory, NodeArray, widen};
use everygraph_format::columns::{ColumnType, SectionNames};
use everygraph_format::container::ResultKey;

use super::column::Column;
use super::frame::Regions;
use super::links::chunk;
use super::{BuildError, Request, invalid};
use crate::array::array;
use crate::egmap::names::cut_to;
use crate::egmap::{Element, MAX_TEXT, MapWriter, RegionKind, Values};

/// The node of a region without such a name.
const NONE: u32 = u32::MAX;
/// Regions whose names are made at once: 1 MiB of them at most.
const REGIONS: usize = 1 << 10;

pub(super) struct Given<'f> {
    values: Column<'f>,
    /// A node whose value is the name of each region.
    nodes: NodeArray<u32>,
}

fn missing() -> BuildError {
    invalid("the most common values of the regions are not stored for this map tree")
}

fn key<S>(request: &Request<'_, S>, kept: &Kept<'_>) -> Result<ResultKey, BuildError> {
    if kept.by != By::Category {
        return Err(invalid("a region has its name from categories"));
    }
    Ok(summary::key(request.tree.graph(), request.tree, kept)?)
}

/// The column of `kept`, which is of text.
fn column<'f, S: ByteSource>(
    request: &Request<'f, S>,
    kept: &Kept<'_>,
) -> Result<Column<'f>, BuildError> {
    let names = SectionNames::new(kept.scope, kept.column);
    let rows = ("the nodes of the graph", request.lists.nodes().into());
    let values = Column::open(request.file, &names, rows)?;
    match values.ty() {
        ColumnType::Dictionary(_) => Ok(values),
        _ => Err(values.wrong("is not of text")),
    }
}

/// The most bytes that the names of `regions` regions take, and what they are found with beside
/// them; 0 without a column to name them by.
pub(super) fn bytes<S: ByteSource>(
    request: &Request<'_, S>,
    regions: u64,
) -> Result<(u64, u64), BuildError> {
    let Some(kept) = request.label else {
        return Ok((0, 0));
    };
    let stored = request.file.find_result(&key(request, kept)?)?;
    stored.ok_or_else(missing)?;
    column(request, kept)?;
    // The nodes with a value of each region; and of each value kept, a node and how many have it.
    let found = (1 + 2 * u64::from(kept.k)).saturating_mul(4 * regions);
    Ok((4 * regions, found))
}

impl<'f> Given<'f> {
    /// Those that `request` asks for. The most common value of a region names it, but where more
    /// of its nodes have none. The root is the graph, and what no community holds together has no
    /// name (§ 5.3).
    pub(super) fn find<S: ByteSource>(
        request: &Request<'f, S>,
        regions: &Regions,
        memory: &Memory,
    ) -> Result<Option<Self>, BuildError> {
        let Some(kept) = request.label else {
            return Ok(None);
        };
        let values = column(request, kept)?;
        let found = Summary::find(request.file, &key(request, kept)?, memory)?;
        let found = found.ok_or_else(missing)?;
        let [(_, valued), (_, category), (_, count)] = &found.parts[..] else {
            return Err(missing());
        };
        // No summary keeps 0 values.
        let k = kept.k.max(1) as usize;
        let len = regions.count();
        if [valued, category, count].map(NodeArray::len) != [len, len * k, len * k] {
            return Err(missing());
        }
        // A file may say anything.
        let all = request.lists.nodes();
        if (0..len * k).any(|i| count[i] > 0 && category[i] >= all) {
            return Err(invalid(
                "the most common value of a region is that of no node",
            ));
        }
        let nodes = array(memory, "map names given", len, |g| {
            let has_name = regions.kind[g] != RegionKind::Root && !regions.kind[g].is_left_over();
            let without = regions.nodes[g].saturating_sub(valued[g]);
            let (node, most) = (category[g * k], count[g * k]);
            let kind = (has_name && most >= without.max(1)).then(|| values.kind(node.into()));
            let text = kind.flatten().map(|kind| values.text(kind));
            // The empty text is no name.
            text.filter(|text| !text.as_ref().is_ok_and(|text| text.is_empty()))
                .map_or(NONE, |_| node)
        })?;
        Ok(Some(Self { values, nodes }))
    }

    /// The name of region `g`, cut where it is long; empty for none.
    pub(super) fn name(&self, g: usize) -> Result<String, BuildError> {
        let node = u64::from(self.nodes[g]);
        let kind = (self.nodes[g] != NONE).then(|| self.values.kind(node));
        let Some(kind) = kind.flatten() else {
            return Ok(String::new());
        };
        let mut name = self.values.text(kind)?.to_owned();
        cut_to(&mut name, MAX_TEXT);
        Ok(name)
    }

    /// Writes `regions.name.*`, if a region has a name.
    pub(super) fn write<K: ByteSink>(&self, writer: &mut MapWriter<K>) -> Result<(), BuildError> {
        if self.nodes.iter().all(|&node| node == NONE) {
            return Ok(());
        }
        let some = |from: usize| {
            let all = from..self.nodes.len().min(from + REGIONS);
            all.map(|g| self.name(g)).collect::<Result<Vec<_>, _>>()
        };
        let batches = || (0..self.nodes.len()).step_by(REGIONS);
        let mut end = 0;
        let mut ends = Vec::from([0]);
        writer.begin_array("regions.name.offsets", Element::U64, chunk(Element::U64))?;
        for from in batches() {
            for name in some(from)? {
                end += widen(name.len());
                ends.push(end);
            }
            writer.write_values(Values::U64(&ends))?;
            ends.clear();
        }
        writer.end_array()?;
        writer.begin_array("regions.name.bytes", Element::U8, chunk(Element::U8))?;
        for from in batches() {
            writer.write_values(Values::U8(some(from)?.concat().as_bytes()))?;
        }
        Ok(writer.end_array()?)
    }
}
