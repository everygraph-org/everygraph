// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The errors of the format: what each says and what it carries.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use everygraph_core::{InsufficientBudget, ReadError, WriteError};
use everygraph_format::adjacency::{DecodeError, EncodeError, FormatError, ListError};
use everygraph_format::columns::ColumnError;
use everygraph_format::container::{Codec, ContainerError, FORMAT, FormatVersion};
use everygraph_format::identity::DigestError;

/// A failure of the bytes below is the source of the error that carries it, through the
/// container and the columns; other errors have no source.
#[test]
fn a_read_or_write_failure_is_the_source_of_the_error() {
    use std::error::Error as _;

    let read = || ReadError::Backend("the disk".into());
    let write = || WriteError::Backend("the disk".into());
    let carried: [(Box<dyn std::error::Error>, String); 4] = [
        (Box::new(ContainerError::Read(read())), read().to_string()),
        (
            Box::new(ContainerError::Write(write())),
            write().to_string(),
        ),
        (Box::new(ColumnError::Read(read())), read().to_string()),
        (
            Box::new(ColumnError::Container(ContainerError::Read(read()))),
            ContainerError::Read(read()).to_string(),
        ),
    ];
    for (error, cause) in carried {
        assert_eq!(
            error.source().map(ToString::to_string),
            Some(cause),
            "{error}"
        );
    }
    assert!(ContainerError::NotAContainer.source().is_none());
    assert!(ColumnError::Invalid("a column").source().is_none());
}

/// Each error says what went wrong in words of its own and names every value it carries:
/// no two errors read alike, and each message holds the values it was given. An error
/// that wraps another says what the inner one says.
#[test]
fn an_error_message_names_what_it_carries_and_no_two_read_alike() {
    let budget = || InsufficientBudget::new("a test buffer", 7_001, 7_002);
    let decode = || DecodeError::Corrupt {
        first: 7_003,
        end: 7_004,
    };
    let named = || "sec7".to_owned();
    let reads = FORMAT.to_string();
    let later = ["7005.7006", &reads, "a later version", "build it again"];
    let own: Vec<(String, &[&str])> = vec![
        (ContainerError::NotAContainer.to_string(), &[]),
        (ContainerError::NotCommitted.to_string(), &[]),
        (ContainerError::UnsupportedByteOrder.to_string(), &[]),
        (
            ContainerError::UnsupportedVersion {
                file: FormatVersion {
                    major: 7_005,
                    minor: 7_006,
                },
                reads: FORMAT,
            }
            .to_string(),
            &later,
        ),
        (
            ContainerError::UnsupportedFeatures { required: 0x700 }.to_string(),
            &["0x700"],
        ),
        (
            ContainerError::UnsupportedFeatures { required: 0x701 }.to_string(),
            &["segments", "0x701"],
        ),
        (ContainerError::Corrupt("rule 7").to_string(), &["rule 7"]),
        (
            ContainerError::Read(ReadError::Damaged {
                section: named().into(),
            })
            .to_string(),
            &["sec7", "not those that were written"],
        ),
        (
            ContainerError::UnsupportedCodec {
                name: named(),
                codec: Codec::new(7),
            }
            .to_string(),
            &["sec7", "codec 7"],
        ),
        (
            ContainerError::NoSuchSection(named()).to_string(),
            &["no section \"sec7\""],
        ),
        (
            ContainerError::NameTaken(named()).to_string(),
            &["sec7", "already"],
        ),
        (ContainerError::InvalidName.to_string(), &["1024"]),
        (
            ContainerError::NotProvenance(named()).to_string(),
            &["sec7", "not a provenance"],
        ),
        (
            ContainerError::StillReferenced {
                name: named(),
                by: "by7".to_owned(),
            }
            .to_string(),
            &["sec7", "by7"],
        ),
        (
            ContainerError::InvalidProvenance("rule 8").to_string(),
            &["provenance", "rule 8"],
        ),
        (
            ContainerError::InvalidResult("rule 9").to_string(),
            &["result", "rule 9"],
        ),
        (
            ContainerError::TooLarge("limit 7").to_string(),
            &["too large", "limit 7"],
        ),
        (ContainerError::Poisoned.to_string(), &["earlier write"]),
        (ContainerError::Recovered.to_string(), &["older commit"]),
        (
            ContainerError::GenerationExhausted.to_string(),
            &["2^64 - 1"],
        ),
        (
            ContainerError::NoIdentity.to_string(),
            &["no graph identity"],
        ),
        (
            ContainerError::Reserved(named()).to_string(),
            &["sec7", "seg/"],
        ),
        (FormatError::Truncated.to_string(), &["shorter"]),
        (FormatError::BadMagic.to_string(), &["magic"]),
        (
            FormatError::UnsupportedVersion(7_008).to_string(),
            &["version 7008"],
        ),
        (FormatError::UnsupportedFlags(0x709).to_string(), &["0x709"]),
        (
            FormatError::Length {
                expected: 7_011,
                actual: 7_012,
            }
            .to_string(),
            &["7011", "7012"],
        ),
        (
            FormatError::Invalid("rule 10").to_string(),
            &["index", "rule 10"],
        ),
        (
            EncodeError::Offsets("rule 11").to_string(),
            &["offsets", "rule 11"],
        ),
        (
            EncodeError::NotIncreasing { node: 7_013 }.to_string(),
            &["node 7013"],
        ),
        (
            EncodeError::OutOfMemory { bytes: 7_014 }.to_string(),
            &["7014 bytes", "encode"],
        ),
        (decode().to_string(), &["corrupt", "7003..7004"]),
        (
            ListError::OutOfMemory { bytes: 7_015 }.to_string(),
            &["7015 bytes", "list"],
        ),
        (
            DigestError::List(7_016, "rule 12").to_string(),
            &["node 7016", "rule 12"],
        ),
        (
            DigestError::Missing(named()).to_string(),
            &["no section sec7"],
        ),
        (DigestError::TooLarge(7_017).to_string(), &["7017 bytes"]),
        (
            ColumnError::Invalid("rule 16").to_string(),
            &["invalid", "rule 16"],
        ),
        (
            ColumnError::Unsupported("rule 17").to_string(),
            &["unsupported", "rule 17"],
        ),
        (
            ColumnError::Input("rule 18").to_string(),
            &["cannot write", "rule 18"],
        ),
        (
            ColumnError::TooLarge("rule 19").to_string(),
            &["too large", "rule 19"],
        ),
    ];
    let mut seen = BTreeSet::new();
    for (message, says) in &own {
        assert!(seen.insert(message), "said twice: {message}");
        for part in *says {
            assert!(message.contains(part), "{message:?} does not say {part:?}");
        }
    }
    let disk = || ReadError::Backend("disk 7".into());
    let corrupt = || ContainerError::Corrupt("rule 13");
    let wrapped: [(String, String); 13] = [
        (
            EncodeError::Budget(budget()).to_string(),
            budget().to_string(),
        ),
        (
            EncodeError::Decode(decode()).to_string(),
            decode().to_string(),
        ),
        (
            ListError::Decode(decode()).to_string(),
            decode().to_string(),
        ),
        (
            ListError::Budget(budget()).to_string(),
            budget().to_string(),
        ),
        (
            DigestError::Budget(budget()).to_string(),
            budget().to_string(),
        ),
        (DigestError::Read(disk()).to_string(), disk().to_string()),
        (
            DigestError::Container(corrupt()).to_string(),
            corrupt().to_string(),
        ),
        (
            DigestError::Adjacency(FormatError::BadMagic).to_string(),
            FormatError::BadMagic.to_string(),
        ),
        (
            DigestError::Column(ColumnError::Invalid("rule 14")).to_string(),
            ColumnError::Invalid("rule 14").to_string(),
        ),
        (
            ColumnError::Container(corrupt()).to_string(),
            corrupt().to_string(),
        ),
        (ColumnError::Read(disk()).to_string(), disk().to_string()),
        (ContainerError::Read(disk()).to_string(), disk().to_string()),
        (
            ContainerError::Write(WriteError::Backend("disk 7".into())).to_string(),
            "disk 7".to_owned(),
        ),
    ];
    for (outer, inner) in wrapped {
        assert!(outer.contains(&inner), "{outer:?} does not say {inner:?}");
    }
}
