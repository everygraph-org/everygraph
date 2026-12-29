// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The blocks of a section (`docs/spec/eg-container.md` § 3.1, § 7): a read gives the bytes
//! that were written, or names the section; and the values that check them are made in the one
//! pass that writes the section, in a few pages of memory.

#![cfg(not(miri))]
#![allow(
    clippy::cast_possible_truncation,
    reason = "test code: sections of a few megabytes"
)]

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use everygraph_core::{
    Budget, ByteSink, ByteSource, Memory, MemoryKind, MemorySource, NodeId, ReadError, Reservation,
    WriteError,
};
use everygraph_format::adjacency::{Adjacency, Batch, DecodeError, ListError, encode};
use everygraph_format::columns::{ColumnSpec, ColumnType, write_column};
use everygraph_format::container::{
    BLOCK, Container, ContainerError, Kind, Writer, compact, writing_bytes,
};

use crate::support::{Counting, Unmapped, bytes};

type Mem = MemorySource<Vec<u8>>;

/// Values of blocks in a page of them.
const PAGE: u64 = BLOCK / 8;

fn is_damaged<T>(read: &Result<T, ReadError>) -> bool {
    matches!(read, Err(ReadError::Damaged { section }) if &**section == "s")
}

/// Every read of `file`, whose section `s` was written as `body`, and whose blocks `lost` do
/// not read.
fn reads<S: ByteSource>(file: &Container<S>, body: &[u8], lost: &Range<u64>, case: &str) {
    let section = file.section("s").unwrap();
    let len = body.len() as u64;
    let near = |at: u64| [at.saturating_sub(1), at, at + 1];
    let mut places: Vec<u64> = [
        0,
        lost.start * BLOCK,
        lost.end * BLOCK,
        BLOCK,
        PAGE * BLOCK,
        len,
    ]
    .into_iter()
    .flat_map(near)
    .filter(|&at| at <= len)
    .collect();
    places.sort_unstable();
    places.dedup();
    // The parts alone, so that no longer read has checked their blocks, then all the others.
    let parts = places.windows(2).map(|w| w[0]..w[1]);
    let longer = (places.iter()).flat_map(|&a| places.iter().map(move |&b| a..b));
    for range in parts.chain(longer.filter(|r| r.start < r.end)) {
        let written = &body[range.start as usize..range.end as usize];
        let touches = range.start < lost.end * BLOCK && lost.start * BLOCK < range.end;
        let mut buf = vec![0; written.len()];
        let read = section.read_at(range.start, &mut buf);
        let lent = section.slice(range.clone());
        if touches {
            assert!(is_damaged(&read), "{case}: {range:?} gave {read:?}");
            assert!(lent.is_none(), "{case}: {range:?} was lent");
        } else {
            assert!(read.is_ok() && buf == written, "{case}: {range:?}");
            assert!(lent.is_none_or(|b| b == written), "{case}: {range:?}");
        }
    }
}

/// Fails if a read passes over a block at an end of its range, takes a block for checked once
/// it was found damaged, or takes the value of another block, at the end of a page of values
/// also.
#[test]
fn a_read_of_a_changed_section_gives_what_was_written_or_names_it() {
    let two_pages = (PAGE * BLOCK) as usize;
    for len in [1, 4095, 4096, 4097, 5 * 4096 + 17, two_pages, two_pages + 1] {
        let body = bytes(len as u64, len);
        let mut w = Writer::create(Mem::default()).unwrap();
        w.add_section("s", Kind::PRIVATE, &body, None).unwrap();
        let at = w.get("s").unwrap().offset as usize;
        w.commit().unwrap();
        let image = w.into_sink().into_inner();
        let blocks = (len as u64).div_ceil(BLOCK);
        // At least 16 zeros follow the section, to a multiple of 8 (§ 3.1).
        let values = (at + len + 16).next_multiple_of(8);
        for block in [0, 1, blocks / 2, blocks - 1] {
            let block = block.min(blocks - 1);
            let start = at + (block * BLOCK) as usize;
            let page = block / PAGE;
            let of_page = page * PAGE..blocks.min((page + 1) * PAGE);
            let pages = values + 8 * blocks as usize + 8 * page as usize;
            for (what, byte, lost) in [
                ("its first byte", start, block..block + 1),
                (
                    "its last byte",
                    at + len.min(((block + 1) * BLOCK) as usize) - 1,
                    block..block + 1,
                ),
                ("its value", values + 8 * block as usize + 3, of_page),
                ("the value of its page", pages + 7, 0..blocks),
            ] {
                let case = format!("{len} bytes, block {block}, {what}");
                let mut image = image.clone();
                image[byte] ^= 0x10;
                let mapped = Container::open(Mem::new(image)).unwrap();
                let copied = Container::open(Unmapped(mapped.source())).unwrap();
                if what == "the value of its page" {
                    for read in [mapped.section("s").err(), copied.section("s").err()] {
                        let Some(ContainerError::Read(e)) = read else {
                            panic!("{case}: {read:?}");
                        };
                        assert!(is_damaged(&Err::<(), _>(e)), "{case}");
                    }
                    continue;
                }
                reads(&mapped, &body, &lost, &case);
                reads(&copied, &body, &lost, &case);
            }
        }
    }
}

/// A file in memory that counts the bytes read of it, and refuses to write a byte again.
#[derive(Default)]
struct OnePass {
    inner: Mem,
    read: AtomicU64,
    /// One past the last byte that was written, but for the header blocks.
    end: u64,
}

impl ByteSource for OnePass {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.read.fetch_add(buf.len() as u64, Relaxed);
        self.inner.read_at(offset, buf)
    }
}

impl ByteSink for OnePass {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        if offset >= 2 * BLOCK {
            assert!(offset >= self.end, "byte {offset} is written again");
            self.end = offset + data.len() as u64;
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

/// Fails if a writer reads a section again for the values of its blocks, writes them in another
/// pass, or holds more for them than the plan counts; and if a copy of a section reads more
/// than the section.
#[test]
fn a_section_is_written_with_its_values_in_one_pass_and_a_few_pages_of_memory() {
    let len = 3 << 20;
    let body = bytes(3, len);
    let ledger = Arc::new(Budget::new(writing_bytes(len as u64)));
    let within = |w: Writer<OnePass>| w.within(&Memory::from(Arc::clone(&ledger)));
    let mut w = within(Writer::create(OnePass::default()).unwrap());
    w.add_section("whole", Kind::PRIVATE, &body, None).unwrap();
    let mut pieces = w.begin_section("pieces", Kind::PRIVATE, None).unwrap();
    for piece in body.chunks(5_000) {
        pieces.write(piece).unwrap();
    }
    pieces.finish().unwrap();
    w.commit().unwrap();
    assert_eq!(w.sink().read.load(Relaxed), 0, "the writer read");

    // A column added to the file later.
    let mut w = within(Writer::update(w.into_sink()).unwrap());
    let opening = w.sink().read.load(Relaxed);
    let values: Vec<u64> = (0..100_000).collect();
    let spec = ColumnSpec::new("age", ColumnType::UInt64, 100_000);
    write_column(&mut w, "nodes", &spec, &values[..], None).unwrap();
    w.commit().unwrap();
    assert_eq!(w.sink().read.load(Relaxed), opening, "the update read");
    let peak = ledger.peak();
    assert!(
        (writing_bytes(len as u64) / 2..=writing_bytes(len as u64)).contains(&peak),
        "{peak} bytes for {len}"
    );

    let from = Counting::new(w.into_sink().inner);
    let file = Container::open(&from).unwrap();
    let (_, opening) = from.counts();
    let copy = compact(&file, OnePass::default(), |_| true).unwrap();
    let (_, read) = from.counts();
    let sections: u64 = file
        .entries()
        .iter()
        .map(|e| (e.len + 8).next_multiple_of(8))
        .sum();
    assert_eq!(copy.read.load(Relaxed), 0, "the copy read what it wrote");
    let copied = copy.end - 2 * BLOCK;
    assert!(
        (sections..=copied).contains(&(read - opening)),
        "{} bytes read for {copied}",
        read - opening
    );
    let copy = Container::open(copy.inner).unwrap();
    copy.verify_all().unwrap();
}

/// Each way to read the list of `v` of `lists`, with nothing checked before: a search that needs
/// its first entries, the list alone, a run of lists, and lists here and there, near or far from
/// each other. It gives the first entries of the list, or the error.
fn read_list(lists: &Adjacency<'_>, way: usize, v: u32) -> Result<Vec<u32>, DecodeError> {
    let (id, mut batch) = (NodeId::new(v), Batch::default());
    let nodes = lists.nodes().end;
    let mut far: Vec<u32> = (0..16).map(|i| (v + i * (nodes / 16)) % nodes).collect();
    far.sort_unstable();
    let mut buf = Vec::new();
    let mut held = Reservation::empty(&Memory::unlimited(), "test", MemoryKind::Anonymous);
    match way {
        0 => match lists.neighbors_prefix(id, 2, &mut buf, &mut held) {
            Ok(list) => return Ok(list.to_vec()),
            Err(ListError::Decode(e)) => return Err(e),
            Err(e) => panic!("{e}"),
        },
        1 => return Ok(lists.decode_list(id, &mut batch)?.targets[..2].to_vec()),
        2 => lists.decode_nodes(v..v + 1, 1, &mut batch).map(|_| ())?,
        3 => lists
            .decode_picked(&[v], 2, usize::MAX, &mut batch)
            .map(|_| ())?,
        _ => lists
            .decode_picked(&far, 2, usize::MAX, &mut batch)
            .map(|_| ())?,
    }
    let list = batch.iter().find(|list| list.node == id).unwrap();
    Ok(list.targets[..2].to_vec())
}

/// Fails if one way to read a list gives entries of a block that was not compared, of a long
/// list also when the damage is after what is asked for, and if the lists that are far from each
/// other are read without. The adjacency is larger than what a reader takes for near.
#[test]
fn each_way_to_read_a_list_checks_the_blocks_of_the_whole_list() {
    let nodes = 250_000_u32;
    let hub = 100_000;
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..nodes {
        match v == hub {
            true => targets.extend((0..nodes).step_by(9)),
            false => targets.extend([v / 2, v / 2 + 1 + v % 1000]),
        }
        offsets.push(targets.len() as u64);
    }
    let encoded = encode(&offsets, &targets).unwrap();
    assert!(encoded.index.as_bytes().len() + encoded.data.len() > 1 << 19);
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    let entry = (w.add_section("s", Kind::PRIVATE, &encoded.data, None)).unwrap();
    w.commit().unwrap();
    let whole = w.into_sink().into_inner();
    let place = |v: u32| {
        let ranges = encoded.index.data_ranges(v..v + 1);
        ranges.into_iter().find(|r| !r.is_empty()).unwrap()
    };
    assert!(place(hub).end - place(hub).start > 4 * BLOCK, "a long list");
    for (v, at) in [
        (hub, place(hub).end - 1),
        (hub, place(hub).start),
        (50_000, place(50_000).start),
        (nodes - 1, encoded.data.len() as u64 - 1),
    ] {
        let mut changed = whole.clone();
        changed[(entry.offset + at) as usize] ^= 1;
        for way in 0..5 {
            for (bytes, damaged) in [(&whole, false), (&changed, true)] {
                let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
                let section = file.section("s").unwrap();
                let lists = Adjacency::of(&encoded.index, section.data_part()).unwrap();
                let read = read_list(&lists, way, v);
                let from = offsets[v as usize] as usize;
                match damaged {
                    true => assert!(
                        matches!(&read, Err(DecodeError::Damaged { section }) if **section == *"s"),
                        "way {way}, node {v}, byte {at}: {read:?}"
                    ),
                    false => assert_eq!(read.unwrap(), targets[from..from + 2], "way {way}"),
                }
            }
        }
    }
}

/// Fails if a block that threads check at the same moment is counted for each of them: the
/// reader of the lists would then believe that all were checked, and read the last without.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "threads that start at one moment, not a split of work"
)]
fn a_block_that_threads_check_together_is_counted_once() {
    // A path, whose data part has some 40 blocks.
    let nodes = 60_000_u32;
    let (mut offsets, mut targets) = (vec![0_u64], Vec::new());
    for v in 0..nodes {
        targets.extend(v.checked_sub(1).into_iter().chain(Some(v + 1)));
        targets.retain(|&u| u < nodes);
        offsets.push(targets.len() as u64);
    }
    let encoded = encode(&offsets, &targets).unwrap();
    let mut w = Writer::create(MemorySource::new(Vec::new())).unwrap();
    let entry = (w.add_section("s", Kind::PRIVATE, &encoded.data, None)).unwrap();
    w.commit().unwrap();
    let mut file = w.into_sink().into_inner();
    file[(entry.offset + entry.len - 1) as usize] ^= 1;
    // The lists of the last block, and some before it.
    let last = nodes - 2 * BLOCK as u32;
    for _ in 0..50 {
        let file = Container::open(MemorySource::new(&file[..])).unwrap();
        let section = file.section("s").unwrap();
        let lists = Adjacency::of(&encoded.index, section.data_part()).unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    start.wait();
                    for v in (0..last).step_by(100) {
                        lists
                            .decode_list(NodeId::new(v), &mut Batch::default())
                            .unwrap();
                    }
                });
            }
        });
        let mut batch = Batch::default();
        let read = lists.decode_list(NodeId::new(nodes - 1), &mut batch);
        assert!(matches!(read, Err(DecodeError::Damaged { .. })), "{read:?}");
    }
}
