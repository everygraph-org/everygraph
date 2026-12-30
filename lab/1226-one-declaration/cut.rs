// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226: the stages of a build, from the read of the identifiers to the lists, in the
//! form that the passes of the dictionary have. The one table gives the plan before the read, the
//! plan at the cut and the ledger of the tests what they had from `before`, `Through`,
//! `beyond_cut`, `spilled` and `BuildStage::arrays`.

use everygraph_core::Rounding;
use everygraph_core::stage;
use everygraph_core::stage::{Bytes, Table, at_most, elastic, exactly, unreserved};

use super::super::layout::{Holders, index_bytes, index_room};
use super::super::rows::{Ends, ItemCounts};
use super::{
    BuildStage, COUNTS, Cut, DIGESTS, DIRECTORY, INDEX, ITEMS, LISTS, MAPPED, RESIDENT, SPILLED,
    SPILLS, TALLIES, tallies_bytes,
};
use crate::text::SCRATCH_IN_MEMORY;

use Pass::{Counting, Cutting, Filling, Identifiers, Writing};

// count: the stages of a build
/// What the terms of a build follow beside its input: its cut, and what its plan decides.
pub(in crate::build) struct At {
    pub(in crate::build) threads: usize,
    pub(in crate::build) cut: Holders,
    /// The blocks that the dictionary reads, where they are not given back, and its passes.
    pub(in crate::build) read: u64,
    pub(in crate::build) working: u64,
    /// The scratch held in memory while the dictionary is built.
    pub(in crate::build) building: u64,
    /// The mapped rows, until the cut and from there.
    pub(in crate::build) mapped: [u64; 2],
    /// The resident items: before the cut, what the memory leaves them.
    pub(in crate::build) items: Bytes,
}

stage! {
    /// The stages of a build, from the read of its identifiers to its lists.
    pub(in crate::build) enum Pass {
        Identifiers = "identifiers", Counting = "counting", Cutting = "cutting",
        Filling = "filling", Writing = "writing",
    }

    /// What it holds in them.
    enum Held(of: &Cut<'_>, at: &At) {
        Digests = DIGESTS, Identifiers.. => exactly(of.shape.digests());
        Reader = "lists of the reader", Identifiers.. => exactly(of.held.reader);
        Tallies = TALLIES, Identifiers..=Identifiers => at_most(of.tallies(at.threads));
        Scratch = SCRATCH_IN_MEMORY, Identifiers..=Identifiers => at_most(at.building),
            Counting.. => exactly(of.held.scratch.unwrap_or(0));
        Dictionary = RESIDENT, Identifiers..=Identifiers => elastic(at.working),
            Counting.. => exactly(of.held.dictionary);
        Blocks = "input blocks in flight", Identifiers..=Identifiers => at_most(at.read),
            Counting..=Filling => at_most(of.shape.reading(at.threads, of.sizes)),
            Writing..=Writing => unreserved(of.heap(at.threads));
        Rows = MAPPED, Counting..=Counting => elastic(at.mapped[0]),
            Cutting..=Filling => exactly(at.mapped[1]);
        Counts = COUNTS, Counting..=Counting => exactly(of.held.counts),
            Cutting..=Cutting => exactly(of.counted());
        Directory = DIRECTORY, Cutting..=Writing => exactly(at.cut.directory);
        Index = INDEX, Filling..=Filling => at_most(index_room(of.nodes, of.most_items())),
            Writing..=Writing => at_most(index_bytes(of.nodes.into(), of.most_items()));
        Spills = SPILLS, Filling..=Filling => exactly(at.cut.spill);
        Items = ITEMS, Filling..=Filling => at.items,
            Writing..=Writing => at_most(at.cut.finishing);
        Lists = LISTS, Writing..=Writing => at_most(at.cut.lists);
        Spilled = SPILLED, Filling..=Filling => at_most(of.in_memory(at.cut.spilled)),
            Writing..=Writing => at_most(of.in_memory(at.cut.spilled + at.cut.stored));
    }
}

impl Cut<'_> {
    fn most_items(&self) -> u64 {
        self.shape.most_items(self.directed)
    }

    fn tallies(&self, threads: usize) -> u64 {
        let shape = &self.shape;
        tallies_bytes(shape.blocks, shape.sets(threads), &shape.block)
    }

    /// The items of each node, which are held until the index has their room.
    fn counted(&self) -> u64 {
        let bytes = ItemCounts::bytes_for(self.nodes.into(), Ends::None);
        self.shape.rounding.block(bytes)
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

/// The stages of a build that run, each term in its memory.
pub(in crate::build) type Stage = everygraph_core::stage::Stage<Held>;

/// How many plans were compared, and in how many a stage holds less than in `dev`.
pub(in crate::build) static COMPARED: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The passes of `table` hold what the `old` stages do, but for the pages: no term counts those of
/// a block that another counts.
pub(in crate::build) fn compare(table: &Table, old: &[BuildStage; 4], rounding: Rounding) {
    use std::sync::atomic::Ordering::Relaxed;
    let mut less = false;
    for (pass, old) in [Identifiers, Counting, Filling, Writing]
        .into_iter()
        .zip(old)
    {
        let (held, before) = (table.held(pass.into()), old.held(rounding));
        assert_eq!(table.passes[usize::from(pass)], old.name);
        assert!(
            held <= before && before <= held + rounding.most(old.arrays),
            "{}: {held} for {before}: {table:?} {old:?}",
            old.name,
        );
        less |= held < before;
    }
    COMPARED[0].fetch_add(1, Relaxed);
    COMPARED[1].fetch_add(u64::from(less), Relaxed);
}
