// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the build's tests share: small sizes, a sink that fails, and a graph file read
//! back as keys and lists.

use std::collections::BTreeMap;

use everygraph_core::{
    Budget, ByteSink, ByteSource, Memory, MemoryKind, MemorySource, NodeId, ReadError, Reservation,
    WriteError,
};
use everygraph_format::adjacency::AdjacencyEvents;
use everygraph_format::adjacency::lines::{Adjacency, AdjacencyIndex, encode};
use everygraph_format::container::Container;
use everygraph_ingest::build::{
    Duplicates, GraphOptions, IN_DATA, IN_EVENTS, IN_INDEX, OUT_DATA, OUT_EVENTS, OUT_INDEX,
    SelfLoops, Silent, check,
};
use everygraph_ingest::hooks::BuildTuning;
use everygraph_ingest::ids::{Dictionary, IdColumnType, OwnedKey};

pub const SMALL: BuildTuning = BuildTuning {
    segment_bits: 12,
    bucket_nodes: 5,
    spill_batch: 7,
    resident_items: u64::MAX,
    cache_rows: false,
    transpose_block: 16,
};

/// [`SMALL`], holding at most 40 items in memory: every graph with more spills.
pub const SPILLING: BuildTuning = BuildTuning {
    resident_items: 40,
    ..SMALL
};

/// A graph read back: each node's key as text, and its list of (neighbour, stored
/// events) in the out-adjacency and, when the file holds one, in the in-adjacency.
pub struct Stored {
    pub keys: Vec<String>,
    pub column: IdColumnType,
    pub lists: Vec<Vec<(u32, u64)>>,
    pub in_lists: Option<Vec<Vec<(u32, u64)>>>,
    pub events_section: bool,
    pub parameters: BTreeMap<String, String>,
}

/// The lists of adjacency `names`, with each entry's stored events; `None` when the
/// file does not hold it. The index and the data are those that `encode` gives of the lists,
/// so a build gives the same bytes however it is cut.
fn lists_of(
    file: &Container<MemorySource<&[u8]>>,
    [data, index, events]: [&str; 3],
) -> Option<Vec<Vec<(u32, u64)>>> {
    let section = |name: &str| file.section(name).unwrap().as_slice().unwrap().to_vec();
    file.get(index)?;
    let index = AdjacencyIndex::parse(&section(index)).unwrap();
    let data = section(data);
    let adjacency = Adjacency::new(&index, &data).unwrap();
    let (mut offsets, mut targets) = (
        vec![0; usize::try_from(index.nodes()).unwrap() + 1],
        vec![0; usize::try_from(index.entries()).unwrap()],
    );
    adjacency.decode_all(&mut offsets, &mut targets).unwrap();
    let encoded = encode(&offsets, &targets).unwrap();
    // The flag of the `.events` section comes before the counts, which start at byte 16.
    assert!(encoded.index.as_bytes()[16..] == index.as_bytes()[16..] && encoded.data == data);
    let stored_events = index.has_events().then(|| section(events));
    assert_eq!(stored_events.is_some(), file.get(events).is_some());
    let multiplicities: Vec<u64> = match &stored_events {
        Some(bytes) => AdjacencyEvents::parse(bytes, &index)
            .unwrap()
            .multiplicities()
            .unwrap()
            .collect(),
        None => vec![1; usize::try_from(index.entries()).unwrap()],
    };
    let (mut buf, mut held) = (
        Vec::new(),
        Reservation::empty(&Memory::unlimited(), "list", MemoryKind::Anonymous),
    );
    let mut entries = multiplicities.into_iter();
    let lists = (0..index.nodes())
        .map(|v| {
            let list = adjacency
                .neighbors(NodeId::new(v), &mut buf, &mut held)
                .unwrap();
            list.iter().map(|&t| (t, entries.next().unwrap())).collect()
        })
        .collect();
    Some(lists)
}

pub fn read_back(bytes: &[u8]) -> Stored {
    let checked = check(MemorySource::new(bytes), &Memory::unlimited(), &Silent).unwrap();
    let file = Container::open(MemorySource::new(bytes)).unwrap();
    let lists = lists_of(&file, [OUT_DATA, OUT_INDEX, OUT_EVENTS]).unwrap();
    let in_lists = lists_of(&file, [IN_DATA, IN_INDEX, IN_EVENTS]);
    let events_section = file.get(OUT_EVENTS).is_some();
    assert_eq!(checked.events.is_some(), events_section);
    assert_eq!(checked.in_adjacency, in_lists.is_some());
    let budget = Budget::unlimited();
    let dictionary = Dictionary::open(&budget, |name| file.section(name).ok()).unwrap();
    let keys = (0..checked.nodes)
        .map(|v| match dictionary.key(NodeId::new(v)).unwrap() {
            OwnedKey::UInt(k) => k.to_string(),
            OwnedKey::Int(k) => k.to_string(),
            OwnedKey::Text(k) => k,
            other => panic!("keys come back as {other:?}"),
        })
        .collect();
    let parameters = file.provenance(OUT_DATA).unwrap().unwrap().parameters;
    Stored {
        keys,
        column: dictionary.column(),
        lists,
        in_lists,
        events_section,
        parameters,
    }
}

/// The transpose of `lists`: entry `(v, m)` of the list of `u` becomes `(u, m)` in the
/// list of `v`.
pub fn transposed(lists: &[Vec<(u32, u64)>]) -> Vec<Vec<(u32, u64)>> {
    let mut out = vec![Vec::new(); lists.len()];
    for (u, list) in lists.iter().enumerate() {
        for &(v, m) in list {
            out[usize::try_from(v).unwrap()].push((u32::try_from(u).unwrap(), m));
        }
    }
    out
}

pub fn all_options(directed: bool) -> Vec<GraphOptions> {
    let mut out = Vec::new();
    for self_loops in [SelfLoops::Drop, SelfLoops::Keep] {
        for duplicates in [Duplicates::Events, Duplicates::Collapse, Duplicates::Sum] {
            out.push(GraphOptions {
                directed,
                self_loops,
                duplicates,
            });
        }
    }
    out
}

/// A sink that fails every write after the first `ok` bytes.
#[derive(Debug)]
pub struct FailingSink {
    pub inner: MemorySource<Vec<u8>>,
    pub ok: u64,
    pub written: u64,
}

impl ByteSource for FailingSink {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.inner.read_at(offset, buf)
    }
}

impl ByteSink for FailingSink {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.written += u64::try_from(data.len()).unwrap();
        if self.written > self.ok {
            return Err(WriteError::Backend("injected failure".into()));
        }
        self.inner.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.inner.set_len(len)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        self.inner.sync()
    }
}

/// The bytes of section `name` of the graph file `bytes`, if it holds one.
pub fn section_of(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    let file = Container::open(MemorySource::new(bytes)).unwrap();
    let section = file.section(name).ok()?;
    Some(section.as_slice().unwrap().to_vec())
}
