// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Byte sources: reads agree with slicing for every range, and out-of-bounds reads are errors.

#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

use std::error::Error as _;
use std::ops::Range;
use std::sync::Arc;

use everygraph_core::*;

fn sample(len: u8) -> Vec<u8> {
    (0..len)
        .map(|i| i.wrapping_mul(37).wrapping_add(11))
        .collect()
}

/// Reads the whole source in chunks of at most `chunk` bytes.
fn read_chunked(source: &dyn ByteSource, chunk: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = vec![0_u8; chunk];
    let mut offset = 0_u64;
    while offset < source.len() {
        let rest = usize::try_from(source.len() - offset).unwrap_or(usize::MAX);
        let n = chunk.min(rest);
        source.read_at(offset, &mut buf[..n]).unwrap();
        out.extend_from_slice(&buf[..n]);
        offset += widen(n);
    }
    out
}

fn assert_out_of_bounds(result: Result<(), ReadError>, offset: u64, len: u64, source_len: u64) {
    match result {
        Err(ReadError::OutOfBounds {
            offset: o,
            len: l,
            source_len: s,
        }) => assert_eq!((o, l, s), (offset, len, source_len)),
        other => panic!("expected OutOfBounds, got {other:?}"),
    }
}

#[test]
fn length_is_the_length_of_the_bytes() {
    assert_eq!(MemorySource::new(sample(23)).len(), 23);
    assert!(!MemorySource::new(sample(23)).is_empty());
    assert_eq!(MemorySource::new(Vec::new()).len(), 0);
    assert!(MemorySource::new(Vec::new()).is_empty());
    assert!(MemorySource::<Vec<u8>>::default().is_empty());
}

/// Every (offset, length) pair around a small source behaves like slicing.
#[test]
fn read_at_agrees_with_slicing_for_every_range() {
    let bytes = sample(16);
    let source = MemorySource::new(bytes.as_slice());
    for offset in 0..=18_usize {
        for len in 0..=18_usize {
            let mut buf = vec![0xAA_u8; len];
            let result = source.read_at(widen(offset), &mut buf);
            let range = widen(offset)..widen(offset + len);
            match bytes.get(offset..offset + len) {
                Some(expected) => {
                    result.unwrap();
                    assert_eq!(buf, expected, "offset {offset}, len {len}");
                    assert_eq!(source.slice(range), Some(expected));
                }
                None => {
                    assert_out_of_bounds(result, widen(offset), widen(len), 16);
                    assert_eq!(source.slice(range), None);
                }
            }
        }
    }
}

#[test]
fn an_empty_read_succeeds_up_to_the_end_and_not_beyond() {
    let source = MemorySource::new(sample(8));
    source.read_at(0, &mut []).unwrap();
    source.read_at(8, &mut []).unwrap();
    assert_out_of_bounds(source.read_at(9, &mut []), 9, 0, 8);
}

/// Offsets are `u64` on every target; the largest ones must fail cleanly instead of
/// wrapping (64-bit) or being truncated to an in-bounds index (32-bit).
#[test]
fn huge_offsets_are_out_of_bounds_not_wrapped() {
    let source = MemorySource::new(sample(8));
    let mut buf = [0_u8; 4];
    for offset in [1 << 32, (1 << 32) + 2, u64::MAX - 3, u64::MAX] {
        assert_out_of_bounds(source.read_at(offset, &mut buf), offset, 4, 8);
    }
}

#[test]
fn chunked_reads_reassemble_the_source_and_can_be_repeated() {
    let bytes = sample(200);
    let source = MemorySource::new(bytes.clone());
    for chunk in [1, 7, 64, 200, 4096] {
        let first_pass = read_chunked(&source, chunk);
        let second_pass = read_chunked(&source, chunk);
        assert_eq!(first_pass, bytes, "chunk {chunk}");
        assert_eq!(second_pass, bytes, "chunk {chunk}, second pass");
    }
}

#[test]
fn any_byte_container_can_back_a_source() {
    let bytes = sample(50);
    let owned = MemorySource::new(bytes.clone());
    let borrowed = MemorySource::new(bytes.as_slice());
    let shared = MemorySource::new(Arc::<[u8]>::from(bytes.as_slice()));
    let fixed = MemorySource::new([1_u8, 2, 3]);
    assert_eq!(read_chunked(&owned, 16), bytes);
    assert_eq!(read_chunked(&borrowed, 16), bytes);
    assert_eq!(read_chunked(&shared, 16), bytes);
    assert_eq!(read_chunked(&fixed, 2), [1, 2, 3]);
}

/// Generic code can take a source by value and be handed a reference.
/// The advice a source received.
type Advice = std::sync::Mutex<Vec<(Range<u64>, AccessHint)>>;

/// A source of the bytes 9, 8, 7 that records what it is advised.
struct Recording(Arc<Advice>);

impl ByteSource for Recording {
    fn len(&self) -> u64 {
        3
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        MemorySource::new(&[9_u8, 8, 7][..]).read_at(offset, buf)
    }

    fn as_slice(&self) -> Option<&[u8]> {
        Some(&[9, 8, 7])
    }

    fn advise(&self, range: Range<u64>, hint: AccessHint) {
        self.0.lock().unwrap().push((range, hint));
    }
}

/// Every method of `source` answers as the [`Recording`] below it, and advice reaches it.
fn forwards(source: &impl ByteSource, advised: &Advice) {
    assert_eq!(source.len(), 3);
    assert_eq!(source.as_slice(), Some(&[9_u8, 8, 7][..]));
    assert_eq!(source.slice(1..3), Some(&[8_u8, 7][..]));
    let mut buf = [0; 2];
    source.read_at(1, &mut buf).unwrap();
    assert_eq!(buf, [8, 7]);
    assert!(source.read_at(2, &mut buf).is_err());
    advised.lock().unwrap().clear();
    source.advise(1..2, AccessHint::WillNeed);
    assert_eq!(
        advised.lock().unwrap().as_slice(),
        [(1..2, AccessHint::WillNeed)]
    );
}

/// A sink in memory whose `sync` fails.
struct Unsyncable(MemorySource<Vec<u8>>);

impl ByteSource for Unsyncable {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.0.read_at(offset, buf)
    }
}

impl ByteSink for Unsyncable {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.0.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.0.set_len(len)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        Err(WriteError::Backend("the drive is gone".into()))
    }
}

/// A reference to a source, shared or not, is the same source; a reference to a sink
/// is the same sink, failures included.
#[test]
fn a_reference_to_a_source_is_a_source() {
    let advised = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut source = Recording(Arc::clone(&advised));
    forwards(&&source, &advised);
    let dynamic: &dyn ByteSource = &source;
    forwards(&dynamic, &advised);
    forwards(&&mut source, &advised);

    let mut sink = Unsyncable(MemorySource::new(Vec::new()));
    let by_ref = &mut sink;
    let mut by_ref = &mut *by_ref;
    ByteSink::write_at(&mut by_ref, 2, &[5, 6]).unwrap();
    ByteSink::set_len(&mut by_ref, 3).unwrap();
    assert!(matches!(
        ByteSink::sync(&mut by_ref),
        Err(WriteError::Backend(_))
    ));
    assert_eq!(sink.0.into_inner(), [0, 0, 5]);
}

/// A backend that implements only the two required methods gets the defaults: no
/// slice, and advice that changes nothing.
#[test]
fn the_optional_hooks_default_to_nothing() {
    struct Minimal;
    impl ByteSource for Minimal {
        fn len(&self) -> u64 {
            1
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
            MemorySource::new([42_u8]).read_at(offset, buf)
        }
    }
    assert_eq!(Minimal.as_slice(), None);
    let by_reference: &dyn ByteSource = &Minimal;
    assert_eq!(by_reference.as_slice(), None);
    assert_eq!(by_reference.slice(0..1), None);
    for hint in [
        AccessHint::Normal,
        AccessHint::Sequential,
        AccessHint::Random,
        AccessHint::WillNeed,
    ] {
        Minimal.advise(0..1, hint);
    }
    let mut buf = [0_u8];
    Minimal.read_at(0, &mut buf).unwrap();
    assert_eq!(buf, [42]);
}

#[test]
fn an_in_memory_source_can_be_shared_between_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<MemorySource<Vec<u8>>>();
    assert_send_sync::<MemorySource<Arc<[u8]>>>();
    assert_send_sync::<ReadError>();
}

#[test]
fn errors_describe_themselves_and_keep_their_cause() {
    let out_of_bounds = ReadError::OutOfBounds {
        offset: 10,
        len: 4,
        source_len: 12,
    };
    assert_eq!(
        out_of_bounds.to_string(),
        "read of 4 bytes at offset 10 is outside a source of 12 bytes"
    );
    assert!(out_of_bounds.source().is_none());

    let backend = ReadError::Backend("connection reset".into());
    assert_eq!(backend.to_string(), "connection reset");
    assert_eq!(backend.source().unwrap().to_string(), "connection reset");
}
