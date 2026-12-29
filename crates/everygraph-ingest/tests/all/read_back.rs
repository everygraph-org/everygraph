// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the public accessors of a read give back: the columns of a batch, the plain text
//! of a compressed input and the cause of a failed read.

use std::error::Error;

use everygraph_core::{ByteSource, Memory, MemorySource, ReadError};
use everygraph_ingest::text::{Delimiter, Ids, Strings, TextError, TextOptions, TextReader};

#[test]
fn a_batch_gives_its_columns_back() {
    let options = TextOptions {
        kind: Some("3".into()),
        ..TextOptions::default()
    };
    let reader = TextReader::open_within(
        MemorySource::new(&b"from,to,x\na,b,x\nc,d,\"y\"\"z\"\n"[..]),
        &options,
        &Memory::unlimited(),
    )
    .unwrap();
    let batches = reader.read(|b| b).unwrap().batches;
    let [batch] = &batches[..] else {
        panic!("one batch: {batches:?}")
    };
    let Ids::String(sources) = &batch.source else {
        panic!("string ids")
    };
    assert!(!batch.source.is_empty() && !sources.is_empty());
    assert_eq!(sources.iter().collect::<Vec<_>>(), [b"a", b"c"]);
    let kinds = batch.kind.as_ref().unwrap();
    assert_eq!(kinds.iter().collect::<Vec<&[u8]>>(), [&b"x"[..], b"y\"z"]);
    assert!(Ids::Integer(Vec::new()).is_empty() && Strings::default().is_empty());
}

#[test]
fn a_compressed_input_decompresses_to_its_text() {
    let text: Vec<u8> = (0..5_000)
        .flat_map(|i| format!("{i} {}\n", i * 7).into_bytes())
        .collect();
    let gzip = crate::support::gzip(&text);
    let reader = TextReader::open_within(
        MemorySource::new(&gzip[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let mut plain = Vec::new();
    let copied: Result<(), TextError> =
        reader.decompress_into(&Memory::unlimited(), false, |piece| {
            plain.extend_from_slice(piece);
            Ok(())
        });
    copied.unwrap();
    assert!(plain == text, "the plain text differs");
}

/// The delimiter is the one found outside quotes, and a single line of names is a row,
/// not a header.
#[test]
fn detection_skips_quoted_delimiters_and_keeps_a_lone_line() {
    let reader = TextReader::open_within(
        MemorySource::new(&b"\"a,b\";c\n\"d,e\";f\n"[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    assert_eq!(reader.layout().delimiter, Delimiter::Byte(b';'));
    let reader = TextReader::open_within(
        MemorySource::new(&b"a b\n"[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    assert!(reader.layout().header.is_none());
    assert_eq!(reader.read(|b| b.len()).unwrap().batches, [1]);
}

/// A source whose every read fails.
#[derive(Debug)]
struct Failing;

impl ByteSource for Failing {
    fn len(&self) -> u64 {
        100
    }

    fn read_at(&self, _: u64, _: &mut [u8]) -> Result<(), ReadError> {
        Err(ReadError::Backend("the disk is gone".into()))
    }
}

#[test]
fn a_failed_read_keeps_its_cause() {
    let error = TextReader::open_within(Failing, &TextOptions::default(), &Memory::unlimited())
        .unwrap_err();
    assert!(matches!(error, TextError::Read(_)), "{error}");
    let cause = error.source().unwrap();
    assert!(cause.is::<ReadError>(), "{cause}");
}
