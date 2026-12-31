// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Columns held in memory as the input of a build: what a caller with arrays gives.

use everygraph_core::{InsufficientBudget, Memory, widen};
use everygraph_ingest::build::BuildError;
use everygraph_ingest::ids::Keys;
use everygraph_ingest::table::{
    BlockSizes, Columns, Counts, EdgeTable, Edges, Passed, Say, Tallies, Tally,
};
use everygraph_ingest::text::{ReaderBytes, Remarks};

/// The identifiers of a column.
#[derive(Clone, Debug)]
pub enum Ids {
    Int(Vec<i64>),
    UInt(Vec<u64>),
    /// Bytes end to end, and where each value ends.
    Bytes(Vec<u8>, Vec<usize>),
}

impl Ids {
    pub fn len(&self) -> usize {
        match self {
            Self::Int(keys) => keys.len(),
            Self::UInt(keys) => keys.len(),
            Self::Bytes(_, ends) => ends.len(),
        }
    }

    fn keys(&self, rows: std::ops::Range<usize>) -> Keys<'_> {
        match self {
            Self::Int(keys) => Keys::Int(&keys[rows]),
            Self::UInt(keys) => Keys::UInt(&keys[rows]),
            Self::Bytes(bytes, ends) => Keys::Bytes {
                bytes,
                first: rows.start.checked_sub(1).map_or(0, |row| ends[row]),
                ends: &ends[rows],
            },
        }
    }
}

/// A table of arrays, which its batches borrow.
#[derive(Clone, Debug)]
pub struct Arrays {
    pub columns: Columns,
    /// The identifiers of the table of nodes.
    pub nodes: Option<Ids>,
    pub source: Ids,
    pub target: Ids,
    pub weight: Option<Vec<f64>>,
    pub time: Option<Vec<i64>>,
    /// The names of the types of the two ends.
    pub types: Option<[Ids; 2]>,
    /// The rows of a block.
    pub block: usize,
    /// The rows of a batch.
    pub batch: usize,
}

/// The rows of a block, which are never invalid.
#[derive(Debug)]
pub struct Rows(u64, Vec<std::convert::Infallible>);

impl Tally for Rows {
    type Problem = std::convert::Infallible;

    fn rows(&self) -> u64 {
        self.0
    }

    fn reject(&mut self, rows: u64) {
        self.0 -= rows;
    }

    fn problems(&mut self) -> &mut Vec<std::convert::Infallible> {
        &mut self.1
    }
}

impl EdgeTable for Arrays {
    type Buffers = ();
    type Tally = Rows;

    fn columns(&self) -> Columns {
        self.columns.clone()
    }

    fn blocks(&self) -> Result<usize, BuildError> {
        Ok(self.node_blocks() + self.source.len().div_ceil(self.block))
    }

    fn node_blocks(&self) -> usize {
        self.nodes.as_ref().map_or(0, Ids::len).div_ceil(self.block)
    }

    fn first_row(&self, block: usize) -> u64 {
        widen(block * self.block)
    }

    fn block_sizes(&self) -> BlockSizes {
        BlockSizes {
            name: "arrays",
            memory: 0,
            pages: 0,
            coded: 0,
            batch_rows: widen(self.batch),
            batches: 1,
            tally: widen(size_of::<Option<Rows>>()),
            problems: 0,
            kept: 0,
        }
    }

    fn holds(&self) -> ReaderBytes {
        ReaderBytes::default()
    }

    fn hold_in(&self, _: &Memory) -> Result<(), InsufficientBudget> {
        Ok(())
    }

    fn opening(&self) -> (&'static str, u64) {
        ("arrays", 0)
    }

    fn ids_at_most(&self) -> u64 {
        self.node_rows() + widen(2 * self.source.len())
    }

    fn node_rows(&self) -> u64 {
        self.nodes.as_ref().map_or(0, |nodes| widen(nodes.len()))
    }

    fn share(&self, block: usize, rows: u64) -> (u64, u64) {
        let first = (block - self.node_blocks()) * self.block;
        (
            rows.min(widen(self.source.len() - first)),
            widen(self.source.len()),
        )
    }

    fn input_bytes(&self) -> u64 {
        self.node_rows() + widen(self.source.len())
    }

    fn bytes_of(&self, block: usize) -> u64 {
        let blocks = self.node_blocks();
        let (rows, first) = if block < blocks {
            (self.nodes.as_ref().map_or(0, Ids::len), block)
        } else {
            (self.source.len(), block - blocks)
        };
        widen(self.block.min(rows - first * self.block))
    }

    fn tallies(&self, blocks: usize) -> Tallies<Rows> {
        Tallies::new(blocks, 0)
    }

    fn buffers(&self, _: &Memory) {}

    fn read_block<E: From<BuildError>>(
        &self,
        block: usize,
        (): &mut (),
        _: Say,
        mut each: impl FnMut(Edges<'_>) -> Result<(), E>,
    ) -> Result<Rows, E> {
        let of_nodes = self.nodes.as_ref().filter(|_| block < self.node_blocks());
        let [source, target] = of_nodes.map_or([&self.source, &self.target], |nodes| [nodes; 2]);
        let before = of_nodes.map_or(self.node_blocks(), |_| 0);
        let first = (block - before) * self.block;
        let end = (first + self.block).min(source.len());
        for start in (first..end).step_by(self.batch) {
            let rows = start..(start + self.batch).min(end);
            let of_edges = of_nodes.is_none();
            let passed = Passed {
                rows: rows.len(),
                text: 0,
            };
            each(Edges {
                source: source.keys(rows.clone()),
                target: target.keys(rows.clone()),
                weight: (self.weight.as_ref().filter(|_| of_edges)).map(|w| &w[rows.clone()]),
                time: (self.time.as_ref().filter(|_| of_edges)).map(|t| &t[rows.clone()]),
                types: (self.types.as_ref())
                    .map(|types| types.each_ref().map(|names| names.keys(rows.clone()))),
                passed,
            })?;
        }
        Ok(Rows(widen(end - first), Vec::new()))
    }

    fn summarize(&self, tallies: impl Iterator<Item = Rows>) -> Result<Counts, BuildError> {
        let rows: Vec<u64> = tallies.map(|rows| rows.0).collect();
        let (nodes, edges) = rows.split_at(self.node_blocks());
        Ok(Counts {
            rows: edges.iter().sum(),
            node_rows: nodes.iter().sum(),
            invalid_rows: 0,
            invalid_nodes: 0,
            remarks: Remarks::default(),
        })
    }
}
