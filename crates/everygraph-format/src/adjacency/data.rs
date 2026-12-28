// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`DataPart`]: the data part of an adjacency, as its readers take it.

use std::fmt;
use std::ops::Range;

use everygraph_core::{ByteSource, ReadError};

use crate::container::blocks::Checks;

/// The data part of an adjacency: where its bytes are, and, for a section of a graph file, the
/// values that its blocks are checked against.
///
/// A graph's data part is most of its file, and a search or a look-up reads little of it. So its
/// reader checks the blocks that hold the lists it reads, each once, and not the whole part when
/// it opens it. [`Adjacency`](super::Adjacency) does so for bytes in memory. One who reads the
/// bytes through [`source`](Self::source) [`check`](Self::check)s them.
///
/// Any [`ByteSource`] makes one with nothing to check it against: lists that this process made.
#[derive(Clone, Copy)]
pub struct DataPart<'a> {
    source: &'a (dyn ByteSource + Sync),
    /// Its bytes, when they are in memory, unchecked.
    bytes: Option<&'a [u8]>,
    /// What checks its blocks, and the file that has their values.
    checks: Option<Checks<'a>>,
}

impl fmt::Debug for DataPart<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataPart")
            .field("len", &self.len())
            .field("in_memory", &self.bytes.is_some())
            .field("checked", &self.checks.is_some())
            .finish()
    }
}

impl<'a, S: ByteSource + Sync> From<&'a S> for DataPart<'a> {
    fn from(source: &'a S) -> Self {
        Self::new(source, source.as_slice(), None)
    }
}

impl<'a> From<&'a (dyn ByteSource + Sync)> for DataPart<'a> {
    fn from(source: &'a (dyn ByteSource + Sync)) -> Self {
        Self::new(source, source.as_slice(), None)
    }
}

impl<'a> DataPart<'a> {
    pub(crate) fn new(
        source: &'a (dyn ByteSource + Sync),
        bytes: Option<&'a [u8]>,
        checks: Option<Checks<'a>>,
    ) -> Self {
        Self {
            source,
            bytes,
            checks,
        }
    }

    /// The same part, its bytes read from `source`: from the file of a mapped graph.
    #[must_use]
    pub fn through(self, source: &'a (dyn ByteSource + Sync)) -> Self {
        Self::new(source, source.as_slice(), self.checks)
    }

    /// Its length in bytes.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.source.len()
    }

    /// Whether it has no byte: the graph has no edge.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether its bytes are in memory: a heap buffer or a map.
    #[must_use]
    pub fn in_memory(&self) -> bool {
        self.bytes.is_some()
    }

    /// Where its bytes come from, for advice and for reads. What a read gives is not checked.
    #[must_use]
    pub fn source(&self) -> &'a (dyn ByteSource + Sync) {
        self.source
    }

    pub(super) fn bytes(&self) -> Option<&'a [u8]> {
        self.bytes
    }

    pub(super) fn checks(&self) -> Option<Checks<'a>> {
        self.checks
    }

    /// Checks the blocks of `range` that were not checked, in `bytes`, which were read from
    /// there. `range` starts at a multiple of [`BLOCK`](crate::container::BLOCK) and ends at one,
    /// or where the part ends.
    ///
    /// # Errors
    ///
    /// [`ReadError::Damaged`] when a block is not what was written; the errors of the file that
    /// has the values of the blocks.
    pub fn check(&self, range: &Range<u64>, bytes: &[u8]) -> Result<(), ReadError> {
        match self.checks {
            Some(checks) => checks.blocks.check(checks.file, range.start, bytes, range),
            None => Ok(()),
        }
    }
}
