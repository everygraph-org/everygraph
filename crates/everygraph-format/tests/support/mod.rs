// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the format's integration tests share.

#![allow(dead_code, reason = "each test crate uses a part of it")]

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use everygraph_core::{ByteSink, ByteSource, Memory, ReadError, WriteError};
use everygraph_format::adjacency::{IndexBuilder, append_record, encode_events};
use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{Kind, Provenance, Writer};
use everygraph_format::identity;
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::ProptestConfig;

/// Miri interprets the tests about 1000 times slower: it runs a sample.
pub const MIRI: bool = cfg!(miri);

/// Few cases under Miri.
pub fn config() -> ProptestConfig {
    everygraph_oracle::strategies::config(if MIRI { 2 } else { 256 })
}

/// `lists` as offsets and targets.
pub fn csr(lists: &[Vec<u32>]) -> (Vec<u64>, Vec<u32>) {
    let mut offsets = vec![0u64];
    for l in lists {
        offsets.push(offsets.last().unwrap() + l.len() as u64);
    }
    (offsets, lists.concat())
}

/// `len` bytes that depend only on `seed`.
pub fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut rng = SplitMix64::new(seed);
    (0..len).map(|_| rng.next_u64().to_le_bytes()[0]).collect()
}

/// [`identity::seal`], directed as `record` says; a graph whose lists do not decode
/// gets `record` without an identity.
pub fn seal<S: ByteSink + Sync>(w: &mut Writer<S>, name: &str, record: Provenance) {
    let directed = record
        .parameters
        .get("directed")
        .is_some_and(|d| d == "true");
    if identity::seal(w, name, record.clone(), directed, &Memory::unlimited()).is_ok() {
        return;
    }
    let bare: Vec<String> = w
        .entries()
        .filter(|e| e.provenance.is_none() && e.kind != Kind::PROVENANCE)
        .map(|e| e.name.to_string())
        .collect();
    w.add_provenance(name, &record).unwrap();
    for section in bare {
        w.set_provenance(&section, Some(name)).unwrap();
    }
}

/// A source read only by copies, as a file being written is: a reader reads each part
/// it needs into a buffer.
pub struct Unmapped<S>(pub S);

impl<S: ByteSource> ByteSource for Unmapped<S> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.0.read_at(offset, buf)
    }
}

/// A source that counts the reads made through it and their bytes; never mapped, so
/// that every byte is counted.
pub struct Counting<S> {
    pub inner: S,
    pub reads: AtomicU64,
    pub bytes: AtomicU64,
}

impl<S> Counting<S> {
    pub const fn new(inner: S) -> Self {
        Self {
            inner,
            reads: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        }
    }

    /// Reads so far, and their bytes.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.reads.load(Ordering::Relaxed),
            self.bytes.load(Ordering::Relaxed),
        )
    }
}

impl<S: ByteSource> ByteSource for Counting<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
        self.inner.read_at(offset, buf)
    }
}

/// A source that fails, as a bad sector does, every read that touches `bad`; writes go
/// through. The failures of the k-th operation are `everygraph_io::faults`'s.
pub struct Failing<S> {
    pub inner: S,
    pub bad: Range<u64>,
}

impl<S: ByteSource> ByteSource for Failing<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        if offset < self.bad.end && offset + buf.len() as u64 > self.bad.start {
            return Err(ReadError::Backend("injected read error".into()));
        }
        self.inner.read_at(offset, buf)
    }
}

impl<S: ByteSink> ByteSink for Failing<S> {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.inner.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.inner.set_len(len)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        self.inner.sync()
    }
}

/// The index and data of `lists`, written list by list ([`IndexBuilder`],
/// [`append_record`]), with index flag bit 1 when `events`.
pub fn streamed(lists: &[Vec<u32>], events: bool) -> (Vec<u8>, Vec<u8>) {
    let memory = Memory::unlimited();
    let mut index = IndexBuilder::new(&memory, u32::try_from(lists.len()).unwrap()).unwrap();
    let mut data = Vec::new();
    for (v, list) in lists.iter().enumerate() {
        let before = data.len();
        let degree = append_record(u32::try_from(v).unwrap(), list.iter().copied(), &mut data);
        index
            .push(degree.unwrap(), (data.len() - before) as u64)
            .unwrap();
    }
    (index.finish(events).unwrap().to_vec(), data)
}

/// Adds adjacency `name` holding `lists` of (neighbour, events), with a `.events`
/// section when some pair has more than one event.
pub fn add_with_events<S: ByteSink>(w: &mut Writer<S>, name: &str, lists: &[Vec<(u32, u64)>]) {
    let targets: Vec<Vec<u32>> = lists
        .iter()
        .map(|l| l.iter().map(|&(t, _)| t).collect())
        .collect();
    let ms: Vec<u64> = lists.iter().flatten().map(|&(_, m)| m).collect();
    let repeated = ms.iter().any(|&m| m > 1);
    let (index, data) = streamed(&targets, repeated);
    w.add_section(
        &format!("{name}.index"),
        Kind::ADJACENCY_INDEX,
        &index,
        None,
    )
    .unwrap();
    w.add_section(&format!("{name}.data"), Kind::ADJACENCY_DATA, &data, None)
        .unwrap();
    if repeated {
        let events = encode_events(ms.len() as u64, ms.iter().sum(), ms).unwrap();
        w.add_section(
            &format!("{name}.events"),
            Kind::ADJACENCY_EVENTS,
            &events,
            None,
        )
        .unwrap();
    }
}

/// Adds adjacency `name` holding `lists` of (neighbour, rows) as a graph built with
/// `duplicates` = `sum` does: each pair once, and its rows in the column `edges` of its
/// pairs, in batches of `batch_rows` rows (the default when `None`).
pub fn add_summed<S: ByteSink>(
    w: &mut Writer<S>,
    name: &str,
    lists: &[Vec<(u32, u64)>],
    batch_rows: Option<u64>,
) {
    let once: Vec<Vec<(u32, u64)>> = lists
        .iter()
        .map(|l| l.iter().map(|&(t, _)| (t, 1)).collect())
        .collect();
    add_with_events(w, name, &once);
    let rows: Vec<u64> = lists.iter().flatten().map(|&(_, m)| m).collect();
    let mut spec = ColumnSpec::new("edges", ColumnType::UInt64, rows.len() as u64);
    spec.batch_rows = batch_rows.unwrap_or(spec.batch_rows);
    write_column(w, &format!("{name}.pair"), &spec, &rows[..], None).unwrap();
}
