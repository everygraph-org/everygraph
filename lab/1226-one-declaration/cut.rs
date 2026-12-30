// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226: the stages of a build, from the read of the identifiers to the lists, in the
//! form that the passes of the dictionary have. The one table gives the plan before the read, the
//! plan at the cut and the ledger of the tests what they had from `before`, `Through`,
//! `beyond_cut`, `spilled` and `BuildStage::arrays`.

use everygraph_core::Rounding;
use everygraph_core::stage;
use everygraph_core::stage::{Bytes, Table, at_most, elastic, exactly, unreserved};

use super::super::layout::{FILLING_ARRAYS, Holders, Lengths, index_bytes, index_room};
use super::super::lists::largest_section;
use super::super::rows::{Ends, ItemCounts};
use super::{
    BuildStage, COUNTS, Cut, DIGESTS, DIRECTORY, INDEX, ITEMS, LISTS, MAPPED, RESIDENT, SPILLED,
    SPILLS, TALLIES, tallies_bytes,
};
use crate::text::SCRATCH_IN_MEMORY;
use everygraph_format::container::writing_bytes;

use Pass::{
    Building, Copying, Counting, Cutting, Encoding, Filling, Finishing, Indexing, Loading, Reading,
    Sealing,
};

// count: the stages of a build
/// What the terms of a build follow beside its input: its cut, and what its plan decides.
pub(in crate::build) struct At {
    pub(in crate::build) threads: usize,
    pub(in crate::build) cut: Holders,
    /// The blocks that the dictionary reads, and what its passes hold: the read, and those after it.
    pub(in crate::build) read: u64,
    pub(in crate::build) working: [u64; 2],
    /// The scratch held in memory while the dictionary is built.
    pub(in crate::build) building: u64,
    /// The mapped rows, until the cut and from there.
    pub(in crate::build) mapped: [u64; 2],
    /// The resident items: before the cut, what the memory leaves them.
    pub(in crate::build) items: Bytes,
}

stage! {
    /// The passes of a build, from the read of its identifiers to the copy of its dictionary.
    pub(in crate::build) enum Pass {
        Reading = "identifiers read", Building = "identifiers", Counting = "counting",
        Cutting = "cutting", Filling = "filling", Finishing = "lists finished",
        Loading = "spilled lists finished", Indexing = "index written",
        Encoding = "events and columns written", Copying = "dictionary copied",
        Sealing = "identity computed",
    }

    /// What it holds in them.
    enum Held(of: &Cut<'_>, at: &At) {
        Digests = DIGESTS, Reading..=Copying => exactly(of.shape.digests()),
            Sealing.. => at_most(of.shape.digests());
        Reader = "lists of the reader", Reading..=Copying => exactly(of.held.reader),
            Sealing.. => at_most(of.held.reader);
        Tallies = TALLIES, Reading..=Building => exactly(of.tallies(at.threads));
        Scratch = SCRATCH_IN_MEMORY, Reading..=Building => at_most(at.building),
            Counting..=Copying => of.counted(of.held.scratch.unwrap_or(0)),
            Sealing.. => at_most(of.held.scratch.unwrap_or(0));
        Dictionary = RESIDENT, Reading..=Reading => elastic(at.working[0]),
            Building..=Building => elastic(at.working[1]),
            Counting..=Copying => of.counted(of.held.dictionary),
            Sealing.. => at_most(of.held.dictionary);
        Blocks = "input blocks in flight", Reading..=Reading => at_most(at.read),
            Counting..=Filling => exactly(of.shape.reading(at.threads, of.sizes)),
            Finishing.. => unreserved(of.heap(at.threads));
        Rows = MAPPED, Counting..=Counting => elastic(at.mapped[0]),
            Cutting..=Filling => of.counted(at.mapped[1]);
        Counts = COUNTS, Counting..=Counting => of.counted(of.held.counts),
            Cutting..=Cutting => of.counted(of.items_of_nodes());
        Directory = DIRECTORY, Cutting..=Encoding => of.counted(at.cut.directory),
            Copying.. => at_most(at.cut.directory);
        Index = INDEX, Filling..=Filling => at_most(index_room(of.nodes, of.most_items())),
            Finishing.. => at_most(index_bytes(of.nodes.into(), of.most_items())),
            Indexing..=Indexing => at_most(at.cut.steps.index);
        Spills = SPILLS, Filling..=Filling => of.counted(at.cut.spill);
        Items = ITEMS, Filling..=Filling => at.items,
            Finishing..=Finishing => at_most(at.cut.steps.resident),
            Loading..=Loading => at_most(at.cut.steps.loaded);
        Pages = "pages of the edge items", Filling..=Filling => unreserved(of.pages());
        Lists = LISTS, Finishing.. => at_most(at.cut.lists - of.written());
        Written = "writer of the graph file", Finishing.. => at_most(of.written()),
            Copying..=Copying => at_most(at.cut.steps.copy - COPY);
        Encoded = "events section", Encoding..=Encoding => at_most(at.cut.steps.events);
        Copied = "dictionary copy", Copying..=Copying => exactly(COPY);
        Identity = "graph identity", Sealing..=Sealing => at_most(at.cut.steps.identity);
        Free = "kept free", Loading.. => unreserved(at.cut.steps.free);
        Spilled = SPILLED, Filling..=Filling => at_most(of.in_memory(at.cut.spilled)),
            Finishing.. => at_most(of.in_memory(at.cut.spilled + at.cut.stored));
    }
}

impl Cut<'_> {
    /// `bytes` that follow the identifiers or their items: exact once these are counted.
    fn counted(&self, bytes: u64) -> Bytes {
        match self.lengths {
            Lengths::Counted(_) => exactly(bytes),
            Lengths::Known(_) | Lengths::Least(_) => at_most(bytes),
        }
    }

    fn most_items(&self) -> u64 {
        self.shape.most_items(self.directed)
    }

    fn tallies(&self, threads: usize) -> u64 {
        let shape = &self.shape;
        tallies_bytes(shape.blocks, shape.sets(threads), &shape.block)
    }

    /// What the writer of the graph file holds for the largest section of the lists.
    fn written(&self) -> u64 {
        let columns = self.sizes.columns;
        writing_bytes(largest_section(
            self.nodes,
            self.most_items(),
            self.events,
            columns,
        ))
    }

    /// The items of each node, which are held until the index has their room.
    fn items_of_nodes(&self) -> u64 {
        let bytes = ItemCounts::bytes_for(self.nodes.into(), Ends::None);
        if stage::fault(34) {
            return bytes;
        }
        self.shape.rounding.block(bytes)
    }

    /// The pages of the arrays of the items: a segmented array reserves its bytes, and not its pages.
    fn pages(&self) -> u64 {
        if stage::fault(33) {
            0
        } else {
            self.shape.rounding.most(FILLING_ARRAYS)
        }
    }

    /// The heap of the blocks' rows, which the cut does not count as given back.
    fn heap(&self, threads: usize) -> u64 {
        let block = &self.shape.block;
        self.shape.sets(threads) * (block.memory + block.looked_up() - block.pages)
    }

    /// `bytes` of scratch, where that is held in memory.
    fn in_memory(&self, bytes: u64) -> u64 {
        self.held.scratch.map_or(0, |_| bytes)
    }
}
// end

const COPY: u64 = super::super::DICTIONARY_COPY as u64;

/// The stages of a build that run, each term in its memory.
pub(in crate::build) type Stage = everygraph_core::stage::Stage<Held>;

/// The passes of `table` hold what the `old` stages do, but for the pages: no term counts those of
/// a block that another counts.
pub(in crate::build) fn compare(table: &Table, old: &[BuildStage; 4], rounding: Rounding) {
    use std::sync::atomic::Ordering::Relaxed;
    let mut less = false;
    let passes = [
        &[Reading, Building][..],
        &[Counting],
        &[Cutting, Filling],
        &[Finishing, Loading, Indexing, Encoding, Copying, Sealing],
    ];
    for (passes, old) in passes.into_iter().zip(old) {
        let held = passes.iter().map(|&pass| table.held(pass.into()));
        let (held, before) = (held.max().unwrap_or(0), old.held(rounding));
        assert!(
            held <= before && before <= held + rounding.most(old.arrays),
            "{}: {held} for {before}: {table:?} {old:?}",
            old.name,
        );
        less |= held < before;
    }
    let plans = stage::COMPARED[0].fetch_add(1, Relaxed) + 1;
    let fewer = stage::COMPARED[1].fetch_add(u64::from(less), Relaxed) + u64::from(less);
    if let Some(path) = std::env::var_os("LAB_COMPARED") {
        let _ = std::fs::write(path, format!("{plans} {fewer}"));
    }
}
