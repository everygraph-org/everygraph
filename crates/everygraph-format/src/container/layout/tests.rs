// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

fn entry(name: &str, offset: u64, len: u64) -> Entry {
    Entry {
        name: name.into(),
        kind: Kind::new(0x8000_0000).unwrap(),
        codec: Codec::NONE,
        offset,
        len,
        hash: [7; 32],
        values: 0x0807_0605_0403_0201,
        provenance: None,
    }
}

#[test]
fn padding_is_at_least_16_bytes_to_the_next_block() {
    assert_eq!(pad_end(8192, 0), Some(8192 + 4096));
    assert_eq!(pad_end(8192, 4080), Some(8192 + 4096));
    assert_eq!(pad_end(8192, 4081), Some(8192 + 8192));
    assert_eq!(pad_end(u64::MAX - 10, 0), None);
}

/// The values that check a section start at a multiple of 8, at least 16 zero bytes past it:
/// 8 bytes for each 4096 of the section, then 8 for each 4096 of those.
#[test]
fn a_section_ends_after_the_values_that_check_it() {
    for (len, start, end) in [
        (0, 16, 4096),
        (1, 24, 4096),
        (4096 - 16 - 16, 4080, 4096),
        (4096 - 16 - 15, 4088, 8192),
        // 513 blocks: two pages of values.
        (512 * 4096 + 1, 512 * 4096 + 24, 514 * 4096),
    ] {
        assert_eq!(values_start(8192, len), 8192 + start, "{len}");
        assert_eq!(section_end(8192, len), Some(8192 + end), "{len}");
    }
    assert_eq!(section_end(8192, u64::MAX - 8192), None);
    assert_eq!(section_end(8192, u64::MAX - 8192 - 4096), None);
}

#[test]
fn a_header_round_trips_and_any_flipped_bit_tears_it() {
    let h = Header {
        block: 1,
        generation: 9,
        required: 0,
        optional: 4,
        toc_offset: 12288,
        toc_len: 104,
        toc_hash: [3; 32],
    };
    let b = encode_header(&h);
    assert!(matches!(decode_header(&b, 1, FORMAT), Block::Valid(d) if d == h));
    // Every bit natively; a sample under Miri, where each hash takes ~50 ms.
    for bit in (8 * 8..HEADER_USED * 8).step_by(if cfg!(miri) { 61 } else { 1 }) {
        let mut c = b;
        c[bit / 8] ^= 1 << (bit % 8);
        assert!(
            matches!(decode_header(&c, 1, FORMAT), Block::Torn),
            "bit {bit}"
        );
    }
    let mut c = b;
    c[0] ^= 1;
    assert!(matches!(decode_header(&c, 1, FORMAT), Block::Absent));
    // Another number of the format or the other byte order is foreign only with a matching
    // hash: a commit torn after byte 12 or 16 leaves the new magic and byte order over
    // whatever the block held, and must read as torn.
    let rehash = |c: &mut [u8; HEADER_USED]| {
        let own = *blake3::hash(&c[..HEADER_HASHED]).as_bytes();
        c[HEADER_HASHED..].copy_from_slice(&own);
    };
    let another = |file: FormatVersion, reads: FormatVersion| {
        let mut c = b;
        c[12..14].copy_from_slice(&file.major.to_le_bytes());
        c[14..16].copy_from_slice(&file.minor.to_le_bytes());
        if file != FORMAT {
            assert!(matches!(decode_header(&c, 1, reads), Block::Torn));
        }
        rehash(&mut c);
        c
    };
    let of = |major, minor| FormatVersion { major, minor };
    // A reader of 0.4 on the numbers around it, and on those of the files from before the
    // first number, which all said 1.0.
    let reads = of(0, 4);
    for (file, before) in [
        (of(0, 3), true),
        (of(0, 5), false),
        (of(1, 0), true),
        (of(1, 4), false),
    ] {
        match decode_header(&another(file, reads), 1, reads) {
            Block::Foreign(ContainerError::UnsupportedVersion { file: f, reads: r }) => {
                assert_eq!((f, r, f.is_before(r)), (file, reads, before));
            }
            block => panic!("{file}: {block:?}"),
        }
    }
    assert!(matches!(
        decode_header(&another(reads, reads), 1, reads),
        Block::Valid(_)
    ));
    let mut c = b;
    c[8..12].copy_from_slice(&BYTE_ORDER.to_be_bytes());
    assert!(matches!(decode_header(&c, 1, FORMAT), Block::Torn));
    rehash(&mut c);
    assert!(matches!(
        decode_header(&c, 1, FORMAT),
        Block::Foreign(ContainerError::UnsupportedByteOrder)
    ));
    // Any other byte order is not valid even with a matching hash.
    for at in 8..12 {
        let mut c = b;
        c[at] = 0;
        rehash(&mut c);
        assert!(
            matches!(decode_header(&c, 1, FORMAT), Block::Torn),
            "byte {at}"
        );
    }
    // Generation 0 and a block that is not where it says are not valid, even
    // with a matching hash.
    let zero = encode_header(&Header { generation: 0, ..h });
    assert!(matches!(decode_header(&zero, 1, FORMAT), Block::Torn));
    assert!(matches!(decode_header(&b, 0, FORMAT), Block::Torn));
}

#[test]
fn the_name_area_must_be_the_names_in_entry_order() {
    let mut p = entry("p", 8192, 10);
    p.kind = Kind::PROVENANCE;
    let mut entries = [entry("ab", 12288, 1), entry("ac", 16384, 1), p];
    entries[0].provenance = Some("p".into());
    entries[1].provenance = Some("p".into());
    let toc = encode_toc(entries.iter()).unwrap();
    let decoded = decode_toc(&toc, 1 << 20).unwrap();
    // What is held of the names is the name area once: references share it.
    let record = &decoded[2].name;
    assert!(
        decoded[..2]
            .iter()
            .all(|e| Arc::ptr_eq(e.provenance.as_ref().unwrap(), record))
    );
    let held: usize = decoded.iter().map(|e| e.name.len()).sum();
    assert!(held <= toc.len());

    // Entry 1's name taken from entry 0's bytes (names that overlap).
    let mut c = toc.clone();
    c[TOC_HEADER + ENTRY + 56..TOC_HEADER + ENTRY + 60].fill(0);
    assert!(decode_toc(&c, 1 << 20).is_err());
    // Bytes in the name area that belong to no name.
    let mut c = toc.clone();
    c[16..24].copy_from_slice(&6u64.to_le_bytes());
    c.push(b'z');
    assert!(decode_toc(&c, 1 << 20).is_err());
}

#[test]
fn a_toc_round_trips_and_an_entry_has_one_size() {
    let mut p = entry("p", 8192, 10);
    p.kind = Kind::PROVENANCE;
    let mut a = entry("a/b", 12288, 5000);
    a.provenance = Some("p".into());
    let entries = vec![a, p];
    let toc = encode_toc(entries.iter()).unwrap();
    assert_eq!(toc.len(), TOC_HEADER + 2 * ENTRY + 4);
    assert_eq!(decode_toc(&toc, 1 << 20).unwrap(), entries);

    // The same table with entries of 88 bytes.
    let mut wide = toc[..TOC_HEADER].to_vec();
    wide[12..16].copy_from_slice(&88u32.to_le_bytes());
    for i in 0..2 {
        wide.extend_from_slice(&toc[TOC_HEADER + i * ENTRY..][..ENTRY]);
        wide.extend_from_slice(&[0xEE; 8]);
    }
    wide.extend_from_slice(&toc[TOC_HEADER + 2 * ENTRY..]);
    let error = decode_toc(&wide, 1 << 20).unwrap_err();
    assert!(error.to_string().contains("an invalid size"), "{error}");
}

/// A table that breaks a rule is refused with that rule's reason.
#[test]
fn a_toc_with_broken_structure_is_refused_for_its_reason() {
    let refers = |name: &str, record: bool, to: Option<&str>| Entry {
        kind: if record {
            Kind::PROVENANCE
        } else {
            entry(name, 0, 0).kind
        },
        provenance: to.map(Into::into),
        ..entry(name, if name.ends_with('b') { 12288 } else { 8192 }, 1)
    };
    let written: [(Vec<Entry>, &str); 6] = [
        (
            vec![entry("a", 8192, 5000), entry("b", 12288, 100)],
            "two sections overlap",
        ),
        (
            vec![entry("b", 8192, 1), entry("a", 12288, 1)],
            "increasing byte order",
        ),
        (
            vec![entry("a", 8193, 1)],
            "does not start at a block boundary",
        ),
        (
            vec![refers("a", true, Some("a"))],
            "a provenance record has a provenance reference",
        ),
        (
            vec![entry("a", 8192, 1), refers("b", false, Some("a"))],
            "names an entry that is not a provenance record",
        ),
        // `compact` could not copy records that refer to records in an order that keeps
        // every reference, cycles included.
        (
            vec![refers("p_a", true, Some("p_b")), refers("p_b", true, None)],
            "a provenance record has a provenance reference",
        ),
    ];
    for (entries, why) in written {
        let error = decode_toc(&encode_toc(entries.iter()).unwrap(), 1 << 20).unwrap_err();
        assert!(error.to_string().contains(why), "{why}: {error}");
    }
    let toc = encode_toc([entry("a", 8192, 100), entry("b", 12288, 100)].iter()).unwrap();
    assert!(decode_toc(&toc, 16384).is_ok());
    type Edit = fn(&mut Vec<u8>);
    let edited: [(Edit, u64, &str); 4] = [
        (|_| {}, 12288, "does not end before the table of contents"),
        (|c| c[TOC_HEADER..TOC_HEADER + 4].fill(0), 1 << 20, "kind 0"),
        (|c| *c.last_mut().unwrap() = 0xFF, 1 << 20, "not UTF-8"),
        (|c| _ = c.pop(), 1 << 20, "the length its header implies"),
    ];
    for (edit, toc_offset, why) in edited {
        let mut c = toc.clone();
        edit(&mut c);
        let error = decode_toc(&c, toc_offset).unwrap_err();
        assert!(error.to_string().contains(why), "{why}: {error}");
    }
}
