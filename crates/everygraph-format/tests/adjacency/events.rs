// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `.events` section round-trips, and is refused when damaged
//! (`docs/spec/eg-adjacency.md` § 3.1, § 5).

use std::sync::Arc;

use everygraph_format::adjacency::{
    AdjacencyEvents, AdjacencyIndex, EncodeError, EventPlaces, FormatError, encode_events,
    events_section_bytes,
};
use proptest::prelude::*;

use super::support::{config, streamed};

/// The events of each entry: a few, or so many that the low part of an offset has 3 bits or more,
/// which cross from one word to the next.
fn multiplicities() -> impl Strategy<Value = Vec<u64>> {
    let most = prop_oneof![Just(5_u64), Just(24), Just(80), Just(5_000)];
    most.prop_flat_map(|most| proptest::collection::vec(1..most, 1..300))
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn events_round_trip(
        multiplicities in multiplicities(),
        extra in any::<prop::sample::Index>(),
    ) {
        let mut multiplicities = multiplicities;
        let at = extra.index(multiplicities.len());
        multiplicities[at] += 1;
        let entries = multiplicities.len() as u64;
        let events: u64 = multiplicities.iter().sum();
        let section = encode_events(entries, events, multiplicities.iter().copied()).unwrap();
        prop_assert_eq!(section.len() as u64, events_section_bytes(entries, events).unwrap());
        let index = one_list_index(entries, true);
        let parsed = AdjacencyEvents::parse(&section, &index).unwrap();
        prop_assert_eq!(parsed.events(), events);
        prop_assert_eq!(parsed.entries(), entries);
        prop_assert_eq!(parsed.multiplicities().unwrap().collect::<Vec<_>>(), multiplicities.clone());
        let mut start = 0;
        for (e, &m) in multiplicities.iter().enumerate() {
            prop_assert_eq!(parsed.event_range(e as u64).unwrap(), start..start + m);
            start += m;
        }
        // The same offsets where they lie, from any entry on.
        let from = extra.index(multiplicities.len());
        let mut whole = vec![0; multiplicities.len() - from + 1];
        parsed.offsets(from as u64, &mut whole).unwrap();
        let before: u64 = multiplicities[..from].iter().sum();
        prop_assert_eq!(whole[0], before);
        let counts: Vec<u64> = whole.windows(2).map(|w| w[1] - w[0]).collect();
        prop_assert_eq!(&counts, &multiplicities[from..]);
        let places = Arc::new(EventPlaces::of(&parsed).unwrap());
        let mut lie = vec![0; whole.len()];
        parsed.with_places(places).offsets(from as u64, &mut lie).unwrap();
        prop_assert_eq!(lie, whole);
    }
}

/// The index of one node listing `0..entries`, with or without flag bit 1.
fn one_list_index(entries: u64, events: bool) -> AdjacencyIndex {
    let list: Vec<u32> = (0..u32::try_from(entries).unwrap()).collect();
    let (index, _) = streamed(&[list], events);
    AdjacencyIndex::parse(&index).unwrap()
}

#[test]
fn the_events_flag_is_the_only_difference_in_the_index() {
    let lists = vec![vec![1, 2], vec![], vec![0, 5, 9]];
    let (plain, _) = streamed(&lists, false);
    let (flagged, _) = streamed(&lists, true);
    assert_eq!(plain.len(), flagged.len());
    let differ: Vec<usize> = (0..plain.len())
        .filter(|&i| plain[i] != flagged[i])
        .collect();
    assert_eq!(differ, vec![12]);
    assert_eq!(flagged[12], 2);
    assert!(AdjacencyIndex::parse(&flagged).unwrap().has_events());
    assert!(!AdjacencyIndex::parse(&plain).unwrap().has_events());
}

#[test]
fn encode_events_refuses_bad_multiplicities() {
    let bad = |entries, events, m: &[u64]| {
        assert!(
            matches!(
                encode_events(entries, events, m.iter().copied()),
                Err(EncodeError::Offsets(_))
            ),
            "{m:?}"
        );
    };
    bad(2, 2, &[1, 1]);
    bad(2, 3, &[1, 1]);
    bad(2, 3, &[3, 0]);
    bad(2, 3, &[1, 2, 1]);
    bad(2, 4, &[1, 2]);
    bad(3, 5, &[2, 3]);
    assert!(encode_events(2, 3, [1, 2]).is_ok());
}

/// On a 32-bit target, a sequence with a part of more bits than a `usize` counts is not
/// encoded: 2^31 offsets up to 2^31 + 64 have a high part of 2^32 + 64 bits. The sizing
/// rules give its size, as on every target, and `encode_events` refuses with it before it
/// reads a multiplicity; so it does for more entries than a `usize` counts. On a 64-bit
/// target the same counts are a section of 512 MiB.
#[cfg(target_pointer_width = "32")]
#[test]
fn a_sequence_too_long_for_the_target_is_not_encoded() {
    let (entries, events) = ((1_u64 << 31) - 1, (1_u64 << 31) + 64);
    let section = (1 << 29) + 8 + 32;
    assert_eq!(events_section_bytes(entries, events), Some(section));
    for (entries, events, bytes) in [
        (entries, events, section),
        (1 << 32, (1 << 32) + 1, (1 << 30) + 8 + 32),
    ] {
        assert_eq!(
            encode_events(entries, events, std::iter::empty()),
            Err(EncodeError::OutOfMemory { bytes })
        );
    }
}

/// `section` with `value` written at byte `at`.
fn with_header(section: &[u8], at: usize, value: &[u8]) -> Vec<u8> {
    let mut s = section.to_vec();
    s[at..at + value.len()].copy_from_slice(value);
    s
}

/// An `.events` section that breaks a rule of its header or does not fit its index is
/// refused when it is opened, for its reason. Huge counts never wrap: the length is
/// computed with checked arithmetic.
#[test]
fn hostile_events_sections_are_refused_at_open() {
    type Matches = fn(&FormatError) -> bool;
    let section = encode_events(3, 5, [1, 3, 1]).unwrap();
    let index = || one_list_index(3, true);
    assert!(AdjacencyEvents::parse(&section, &index()).is_ok());
    let length: Matches = |e| matches!(e, FormatError::Length { .. });
    let events = |n: u64| with_header(&section, 24, &n.to_le_bytes());
    let mut longer = section.clone();
    longer.extend_from_slice(&[0; 8]);
    let cases: [(Vec<u8>, AdjacencyIndex, Matches); 11] = [
        (section[..31].to_vec(), index(), |e| {
            *e == FormatError::Truncated
        }),
        (with_header(&section, 0, b"X"), index(), |e| {
            *e == FormatError::BadMagic
        }),
        (
            with_header(&section, 8, &2u32.to_le_bytes()),
            index(),
            |e| *e == FormatError::UnsupportedVersion(2),
        ),
        (
            with_header(&section, 12, &1u32.to_le_bytes()),
            index(),
            |e| *e == FormatError::UnsupportedFlags(1),
        ),
        (section.clone(), one_list_index(3, false), |e| {
            *e == FormatError::Invalid("a .events section for an index without flag bit 1")
        }),
        (section.clone(), one_list_index(4, true), |e| {
            *e == FormatError::Invalid(".events entries differ from the index")
        }),
        (events(3), index(), |e| {
            *e == FormatError::Invalid("a .events section with no repeated pair")
        }),
        (events(u64::MAX), index(), length),
        (events(u64::MAX / 3), index(), length),
        (events(1 << 40), index(), length),
        (longer, index(), length),
    ];
    for (i, (bytes, index, matches)) in cases.into_iter().enumerate() {
        let e = AdjacencyEvents::parse(&bytes, &index).expect_err("must be refused");
        assert!(matches(&e), "case {i}: {e:?}");
    }
}

/// Every bit of the sequence flipped: the parse refuses it at first use, or reads
/// another valid sequence. A sequence of large gaps has low bits, whose flips move an
/// offset by less than a gap, to before the first or onto its neighbour.
#[test]
fn a_damaged_sequence_is_refused_at_first_use() {
    for (events, multiplicities) in [(5, [1, 3, 1]), (40, [1, 30, 9])] {
        let section = encode_events(3, events, multiplicities).unwrap();
        let index = one_list_index(3, true);
        let mut refused = 0;
        for bit in 32 * 8..section.len() * 8 {
            let mut damaged = section.clone();
            damaged[bit / 8] ^= 1 << (bit % 8);
            let parsed = AdjacencyEvents::parse(&damaged, &index).unwrap();
            // A one more or less in the high part, of a bit for each offset and each 2^l events,
            // is the first thing that it sees. The low part is 0 or 3 bits of each offset, in one
            // word of 8 bytes.
            let places = EventPlaces::of(&parsed);
            if bit >= 32 * 8 + usize::from(events == 40) * 64 {
                let ones = "Elias–Fano high part has the wrong number of ones";
                assert_eq!(places.err(), Some(FormatError::Invalid(ones)), "bit {bit}");
            } else {
                assert!(places.is_ok(), "bit {bit}");
            }
            // A reader of a few entries sees what it reads alone, and gives no offsets that
            // are not of three entries.
            let mut offsets = [0; 4];
            let few = EventPlaces::of(&parsed).and_then(|places| {
                let few = AdjacencyEvents::parse(&damaged, &index).unwrap();
                few.with_places(Arc::new(places)).offsets(0, &mut offsets)
            });
            if few.is_ok() {
                assert!(offsets.is_sorted_by(|a, b| a < b), "bit {bit}");
                assert_eq!((offsets[0], offsets[3]), (0, events), "bit {bit}");
            } else {
                assert!(parsed.check().is_err(), "bit {bit}");
            }
            match parsed.check() {
                Err(_) => {
                    refused += 1;
                    assert!(parsed.event_range(0).is_err());
                    assert!(parsed.multiplicities().is_err());
                }
                // Another valid sequence: it still ends at `events` and increases.
                Ok(()) => {
                    let m: Vec<u64> = parsed.multiplicities().unwrap().collect();
                    assert_eq!(m.iter().sum::<u64>(), events, "bit {bit}");
                    assert!(m.iter().all(|&m| m >= 1), "bit {bit}");
                }
            }
        }
        assert!(refused > 0);
    }
}
