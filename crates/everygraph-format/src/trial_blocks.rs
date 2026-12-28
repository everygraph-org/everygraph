// SPDX-License-Identifier: Apache-2.0 OR MIT
//! A trial: the blocks of a data part, checked the first time that they are read.
#![allow(missing_docs, missing_debug_implementations, clippy::all, clippy::pedantic)]

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hash { Blake3, Xxh3 }

#[derive(Debug)]
pub struct Blocks { hash: Hash, shift: u32, len: u64, values: Vec<u8>, seen: Vec<AtomicU64>, left: AtomicU64, hashed: AtomicU64 }

fn value(hash: Hash, at: u64, bytes: &[u8]) -> [u8; 32] {
    match hash {
        Hash::Blake3 => {
            use blake3::hazmat::HasherExt;
            let mut h = blake3::Hasher::new();
            h.set_input_offset(at).update(bytes);
            h.finalize_non_root()
        }
        Hash::Xxh3 => {
            let mut out = [0; 32];
            out[..8].copy_from_slice(&xxhash_rust::xxh3::xxh3_64(bytes).to_le_bytes());
            out
        }
    }
}

impl Blocks {
    pub fn new(hash: Hash, shift: u32, data: &[u8]) -> Self {
        let width = match hash { Hash::Blake3 => 32, Hash::Xxh3 => 8 };
        let mut values = Vec::new();
        for (i, b) in data.chunks(1 << shift).enumerate() {
            values.extend_from_slice(&value(hash, (i as u64) << shift, b)[..width]);
        }
        let blocks = data.len().div_ceil(1 << shift);
        Self { hash, shift, len: data.len() as u64, values, seen: (0..blocks.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(), left: AtomicU64::new(blocks as u64), hashed: AtomicU64::new(0) }
    }
    pub fn forget(&self) { self.seen.iter().for_each(|w| w.store(0, Relaxed)); self.left.store(self.len.div_ceil(1 << self.shift), Relaxed); self.hashed.store(0, Relaxed); }
    pub fn hashed(&self) -> u64 { self.hashed.load(Relaxed) }
    pub fn stored(&self) -> usize { self.values.len() }
    #[inline(always)]
    fn is_seen(&self, b: u64) -> bool { self.seen[(b >> 6) as usize].load(Relaxed) >> (b & 63) & 1 != 0 }
    #[inline(always)]
    pub fn done(&self) -> bool { self.left.load(Relaxed) == 0 }
    /// Checks the blocks of `range`, all of whose bytes `bytes` holds, from offset `base` on.
    #[inline(always)]
    pub fn check(&self, base: u64, bytes: &[u8], range: Range<u64>) -> bool {
        if range.is_empty() { return true; }
        let (first, last) = (range.start >> self.shift, (range.end - 1) >> self.shift);
        let mut b = first;
        while b <= last {
            if !self.is_seen(b) && !self.first(base, bytes, b) { return false; }
            b += 1;
        }
        true
    }
    #[cold]
    #[inline(never)]
    fn first(&self, base: u64, bytes: &[u8], b: u64) -> bool {
        let at = b << self.shift;
        let end = (at + (1 << self.shift)).min(self.len);
        let block = &bytes[(at - base) as usize..(end - base) as usize];
        let v = value(self.hash, at, block);
        let w = if self.hash == Hash::Blake3 { 32 } else { 8 };
        self.hashed.fetch_add(end - at, Relaxed);
        if self.values[b as usize * w..][..w] != v[..w] { return false; }
        if self.seen[(b >> 6) as usize].fetch_or(1 << (b & 63), Relaxed) >> (b & 63) & 1 == 0 { self.left.fetch_sub(1, Relaxed); }
        true
    }
    /// `range` with the whole of the blocks at its ends that were not checked.
    pub fn whole(&self, range: Range<u64>) -> Range<u64> {
        if range.is_empty() { return range; }
        let (first, last) = (range.start >> self.shift, (range.end - 1) >> self.shift);
        let start = if self.is_seen(first) { range.start } else { first << self.shift };
        let end = if self.is_seen(last) { range.end } else { ((last + 1) << self.shift).min(self.len) };
        start..end
    }
}
