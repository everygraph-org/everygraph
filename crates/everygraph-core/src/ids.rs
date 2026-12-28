// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Node ids and edge offsets, and the only sanctioned conversions between them and
//! `usize`.
//!
//! Three integer widths meet in a graph engine, and mixing them silently is how a kernel
//! that passes on x86-64 corrupts data on wasm32:
//!
//! - a **node id** is 32 bits (ADR 0003);
//! - an **edge offset** is 64 bits wherever it is stored or computed, because a graph
//!   with more than 2^32 adjacency entries is ordinary;
//! - an **index into memory** is `usize`, which is 32 bits in the browser.
//!
//! Going up (`u32` → `usize` → `u64`) never loses information and is infallible here.
//! Going down is checked and returns an error instead of truncating.

use std::error::Error;
use std::fmt;

use crate::widen;

/// Dense identifier of a node: the nodes of a graph with `n` nodes are `0..n`.
///
/// It is a plain `u32` in memory and on disk. Use [`NodeId::index`] to index an array.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct NodeId(u32);

impl NodeId {
    /// Wraps a raw id.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw id.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The id as an index into an in-memory array. Never truncates: `usize` is at least
    /// 32 bits wide on every supported target.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

impl From<u32> for NodeId {
    fn from(raw: u32) -> Self {
        Self(raw)
    }
}

impl From<NodeId> for u32 {
    fn from(id: NodeId) -> Self {
        id.0
    }
}

impl TryFrom<u64> for NodeId {
    type Error = NodeIdOverflow;

    /// Fails if `value` is larger than `u32::MAX`.
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        u32::try_from(value)
            .map(Self)
            .map_err(|_| NodeIdOverflow { value })
    }
}

impl TryFrom<usize> for NodeId {
    type Error = NodeIdOverflow;

    /// Fails if `index` is larger than `u32::MAX` (possible on 64-bit targets only).
    fn try_from(index: usize) -> Result<Self, Self::Error> {
        Self::try_from(widen(index))
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Position in an adjacency array: the number of adjacency entries that precede it.
///
/// It is a `u64` wherever it is stored or computed. Convert it with
/// [`EdgeOffset::to_index`] at the point where memory is indexed, and nowhere earlier:
/// on a 32-bit target that conversion is the check that the data fits in memory at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct EdgeOffset(u64);

impl EdgeOffset {
    /// Wraps a raw offset.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw offset.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// The offset as an index into an in-memory array.
    ///
    /// # Errors
    ///
    /// Fails if the offset is larger than `usize::MAX`, which can only happen where
    /// `usize` is 32 bits wide (wasm32, i686).
    pub fn to_index(self) -> Result<usize, OffsetOverflow> {
        usize::try_from(self.0).map_err(|_| OffsetOverflow { value: self.0 })
    }
}

impl From<u64> for EdgeOffset {
    fn from(raw: u64) -> Self {
        Self(raw)
    }
}

impl From<usize> for EdgeOffset {
    /// Never truncates: `usize` is at most 64 bits wide on every supported target.
    fn from(index: usize) -> Self {
        Self(widen(index))
    }
}

impl From<EdgeOffset> for u64 {
    fn from(offset: EdgeOffset) -> Self {
        offset.0
    }
}

impl TryFrom<EdgeOffset> for usize {
    type Error = OffsetOverflow;

    /// Same as [`EdgeOffset::to_index`].
    fn try_from(offset: EdgeOffset) -> Result<Self, Self::Error> {
        offset.to_index()
    }
}

impl fmt::Display for EdgeOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A value that was meant to become a [`NodeId`] does not fit in 32 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeIdOverflow {
    value: u64,
}

impl NodeIdOverflow {
    /// The value that did not fit.
    #[must_use]
    pub const fn value(&self) -> u64 {
        self.value
    }
}

impl fmt::Display for NodeIdOverflow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "node id {} does not fit in 32 bits (the largest node id is {})",
            self.value,
            u32::MAX
        )
    }
}

impl Error for NodeIdOverflow {}

/// An [`EdgeOffset`] does not fit in this platform's `usize`, so the position it names
/// cannot be in memory here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OffsetOverflow {
    value: u64,
}

impl OffsetOverflow {
    /// The offset that did not fit.
    #[must_use]
    pub const fn value(&self) -> u64 {
        self.value
    }
}

impl fmt::Display for OffsetOverflow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "edge offset {} cannot be addressed in memory on this platform ({}-bit addresses)",
            self.value,
            usize::BITS
        )
    }
}

impl Error for OffsetOverflow {}
