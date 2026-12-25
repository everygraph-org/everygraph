// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The hashers of the graph identity's groups and of the column digests.

use super::{COLUMN_TAG, HASH_BUFFER};
use crate::container::ColumnDigest;

/// The hash of one group of lists: for each node its degree (`u64`), then each
/// neighbour (`u32`), each followed by the multiplicity of the pair (`u64`) when some
/// pair of the graph has more than one row. The bytes are gathered on the stack, so that the hash
/// function sees whole runs of its chunks and the pass allocates nothing for them.
pub(super) struct Leaf {
    hasher: blake3::Hasher,
    buf: [u8; HASH_BUFFER],
    len: usize,
    counts: bool,
}

impl Leaf {
    pub(super) fn new(counts: bool) -> Self {
        Self {
            hasher: blake3::Hasher::new(),
            buf: [0; HASH_BUFFER],
            len: 0,
            counts,
        }
    }

    pub(super) fn degree(&mut self, d: u32) {
        self.put(&u64::from(d).to_le_bytes());
    }

    pub(super) fn entry(&mut self, target: u32, multiplicity: u64) {
        self.put(&target.to_le_bytes());
        if self.counts {
            self.put(&multiplicity.to_le_bytes());
        }
    }

    fn put(&mut self, bytes: &[u8]) {
        if self.len + bytes.len() > HASH_BUFFER {
            self.hasher.update(&self.buf[..self.len]);
            self.len = 0;
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }

    pub(super) fn finish(mut self) -> [u8; 32] {
        self.hasher.update(&self.buf[..self.len]);
        *self.hasher.finalize().as_bytes()
    }
}

/// The digest of a column's values, fed row by row (spec § 6, "Column digests"). Short
/// values are gathered on the stack, as in [`Leaf`]: the digest allocates nothing.
pub(crate) struct ColumnHasher {
    head: [u8; 25],
    values: blake3::Hasher,
    nulls: blake3::Hasher,
    buf: [u8; HASH_BUFFER],
    len: usize,
}

impl ColumnHasher {
    /// A digest of a column of `rows` rows whose type has the layout code `code` and
    /// parameters `p1`, `p2`.
    pub(crate) fn new(code: u8, p1: u32, p2: u32, rows: u64) -> Self {
        let mut head = [0u8; 25];
        head[..8].copy_from_slice(COLUMN_TAG);
        head[8] = code;
        head[9..13].copy_from_slice(&p1.to_le_bytes());
        head[13..17].copy_from_slice(&p2.to_le_bytes());
        head[17..].copy_from_slice(&rows.to_le_bytes());
        Self {
            head,
            values: blake3::Hasher::new(),
            nulls: blake3::Hasher::new(),
            buf: [0; HASH_BUFFER],
            len: 0,
        }
    }

    /// The bytes of the next values, in row order. The hash function sees the same
    /// bytes in the same order however they are split.
    pub(crate) fn values(&mut self, bytes: &[u8]) {
        if self.len + bytes.len() > HASH_BUFFER {
            self.flush();
        }
        if bytes.len() >= HASH_BUFFER {
            self.values.update(bytes);
            return;
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }

    /// Row `row` is null.
    pub(crate) fn null(&mut self, row: u64) {
        self.nulls.update(&row.to_le_bytes());
    }

    fn flush(&mut self) {
        self.values.update(&self.buf[..self.len]);
        self.len = 0;
    }

    pub(crate) fn finish(mut self) -> ColumnDigest {
        self.flush();
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.head);
        hasher.update(self.values.finalize().as_bytes());
        hasher.update(self.nulls.finalize().as_bytes());
        ColumnDigest::from_bytes(*hasher.finalize().as_bytes())
    }
}
