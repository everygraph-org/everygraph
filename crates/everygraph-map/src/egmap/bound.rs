// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What [`MapReader::open`](super::MapReader::open) holds beside the file, at most: the
//! 32 MiB of § 9, as the sum of its parts for a file that fills each of them. A build in
//! which the sum passes the bound fails. `tests/heap.rs` measures such files.
//!
//! These are the bytes that the code asks for, a list that moves counted in both its
//! places; an allocator rounds each block up.

use std::mem::size_of;

use super::metadata::{Extent, KnownLayer, Layer, Level, Measure, NodeType, Step, Window};
use super::pmtiles::{Entry, Span};
use super::sections::{ENTRY, NAME, Section, TABLE_ENTRIES, TABLE_HEADER};
use super::{HEAD_LEN, MAX_DECODED_BYTES, pmtiles};
use everygraph_core::usize_of;

/// The bound of § 9.
const BOUND: usize = 32 << 20;

/// The most bytes that an entry of a `BTreeMap` or a `BTreeSet` takes in its nodes: a node
/// has room for 11 entries and 12 children and, but for the root, holds 5 or more.
const fn in_tree<T>() -> usize {
    (11 * size_of::<T>() + 14 * size_of::<usize>()).div_ceil(5)
}

const STRING: usize = size_of::<String>();

/// Each kind of element of the metadata of which there can be many: its least text, with
/// the comma, and what the reader holds of it. A longer text adds at most two bytes for
/// each of its own: a name is held twice at most.
const ELEMENTS: [(&str, usize); 12] = [
    // A step to come: what it is, `step `, and its text.
    (r#"{"":0},"#, size_of::<Step>() + 5 + 6),
    (r#"{"edges":""},"#, size_of::<Step>()),
    (r#"{"window":{"unit":""}},"#, size_of::<Step>() + 5 + 22),
    (
        r#"{"window":{"column":"","unit":"s","from":null,"to":"0"}},"#,
        size_of::<Step>() + size_of::<Window>(),
    ),
    (
        r#"{"weak":null,"baseline":0,"modularity":0},"#,
        size_of::<Level>(),
    ),
    // The names of the measures are in a set, and another has them for the arrays.
    (
        r#"{"name":"a","kind":"","type":""},"#,
        size_of::<Measure>() + 1 + in_tree::<String>() + 1 + in_tree::<&str>(),
    ),
    // The columns of the sums are in a set. An extent is a block of its own.
    (
        r#"{"name":"a","kind":"sum","type":"float64","column":"","between_nodes":null,"between_regions":null},"#,
        size_of::<Measure>() + 1 + 2 * in_tree::<String>() + 1 + in_tree::<&str>(),
    ),
    (
        r#"{"name":"a","kind":"sum","type":"float64","column":"","between_nodes":{"least":0,"most":0},"between_regions":{"least":0,"most":0}},"#,
        size_of::<Measure>()
            + 1
            + 2 * in_tree::<String>()
            + 1
            + in_tree::<&str>()
            + 2 * size_of::<Extent>(),
    ),
    (r#""a":{"type":""},"#, in_tree::<(String, Layer)>() + 1),
    // An origin to come: what it is, `origin `, and its text.
    (
        r#""a":{"type":"uint8","title":"","origin":{"from":""}},"#,
        in_tree::<(String, Layer)>() + 1 + size_of::<KnownLayer>() + 7 + 11,
    ),
    // A kind of a legend. One of them may be empty, and has no more for a byte than a step.
    (r#""a","#, STRING + 1),
    // The names of the types are in a set while they are read.
    (
        r#"{"name":"a","nodes":0},"#,
        size_of::<NodeType>() + 1 + in_tree::<String>() + 1,
    ),
];

const fn largest<const N: usize>(of: [usize; N]) -> usize {
    let mut most = 0;
    let mut i = 0;
    while i < N {
        most = if of[i] > most { of[i] } else { most };
        i += 1;
    }
    most
}

/// The most that the metadata holds: 1 MiB of the element that holds the most for a byte
/// of its text. `At::list` holds a list to it before it reads the values.
pub(super) const METADATA: usize = {
    let mut held = [0; ELEMENTS.len()];
    let mut i = 0;
    while i < held.len() {
        let (text, of) = ELEMENTS[i];
        held[i] = (MAX_DECODED_BYTES * of).div_ceil(text.len());
        i += 1;
    }
    largest(held)
};

/// The keys of one object, which the check of the text compares: at least `"a":0,` each.
const KEYS: usize = (MAX_DECODED_BYTES * (in_tree::<String>() + 1)).div_ceil(6);

/// The head and the root directory, whose entries take 4 bytes or more each.
const ROOT: usize = HEAD_LEN + MAX_DECODED_BYTES / pmtiles::ENTRY_BYTES * size_of::<Entry>();

const TABLE: usize = usize_of(TABLE_ENTRIES);
/// The most arrays of the section table, and with those of four second-level tables.
const FIRST: usize = (HEAD_LEN - TABLE_HEADER) / ENTRY;
const ARRAYS: usize = FIRST + 4 * TABLE;

const SKIPPED: usize = size_of::<(String, Span)>();
/// An array, known or skipped, in its list, and its name.
const ARRAY: usize = NAME + largest([SKIPPED, size_of::<Section>()]);

/// What stays when the second-level tables are read.
const KEPT: usize = ROOT + METADATA + ARRAYS * ARRAY;

/// What inflating 1 MiB takes: its compressed bytes, which are 4 KiB more at most, the
/// buffer as it doubles to 2 MiB, and the state of the codec.
const INFLATED: usize = 5 * MAX_DECODED_BYTES;

/// Where an open holds the most, in its order.
const PEAKS: [usize; 9] = [
    // The metadata is inflated,
    ROOT + INFLATED,
    // its text is checked,
    ROOT + MAX_DECODED_BYTES + KEYS,
    // and is read, beside a key that is not kept, whose buffer doubles too.
    ROOT + MAX_DECODED_BYTES + METADATA + INFLATED,
    // A list has its places, beside all that was read before, and its values are not read.
    ROOT + MAX_DECODED_BYTES + 2 * METADATA,
    // The last second-level table is inflated,
    KEPT - TABLE * ARRAY + INFLATED,
    // and its two lists join those of all, which move.
    KEPT + ARRAYS * size_of::<Section>() + TABLE * (size_of::<Section>() + SKIPPED),
    // The places of all in the file are compared,
    KEPT + ARRAYS * size_of::<Span>(),
    // the skipped arrays are in a set,
    KEPT + ARRAYS * in_tree::<&str>(),
    // and the measures and layers that the metadata does not describe are named.
    KEPT + 2 * TABLE * (in_tree::<String>() + NAME),
];

const _: () = assert!(
    largest(PEAKS) <= BOUND,
    "an open can hold more than § 9 allows"
);

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;

    /// Every figure by hand from the sizes of the types: the table of § 9 has the four parts
    /// of the sixth peak, and the fourth peak beside it.
    #[test]
    fn the_parts_are_those_that_the_specification_adds_up() {
        let types = [
            size_of::<Step>(),
            size_of::<Measure>(),
            size_of::<Extent>(),
            size_of::<(String, Layer)>(),
            size_of::<KnownLayer>(),
            size_of::<Entry>(),
            size_of::<Section>(),
            SKIPPED,
        ];
        assert_eq!(types, [56, 104, 72, 48, 168, 32, 56, 40]);
        // 11 entries and 14 words of 8 bytes, over 5.
        let trees = [
            in_tree::<String>(),
            in_tree::<&str>(),
            in_tree::<(String, Layer)>(),
        ];
        assert_eq!(trees, [76, 58, 128]);
        let held = ELEMENTS.map(|(text, held)| (text.len(), held));
        assert_eq!(
            held,
            [
                (7, 67),
                (13, 56),
                (23, 83),
                (57, 152),
                (42, 40),
                (33, 240),
                (99, 316),
                (131, 460),
                (16, 129),
                (53, 315),
                (4, 25),
                (23, 110)
            ]
        );
        let (root, steps) = (16_384 + 262_144 * 32, 10_036_371);
        assert_eq!((ROOT, METADATA, KEYS), (root, steps, 13_456_726));
        let (all, last) = (255 + 65_536, 16_384);
        let kept = root + steps + all * (56 + 32);
        let text = 1 << 20;
        assert_eq!(
            PEAKS,
            [
                root + 5 * text,
                root + text + 13_456_726,
                root + 6 * text + steps,
                root + text + 2 * steps,
                kept - last * (56 + 32) + 5 * text,
                kept + all * 56 + last * (56 + 40),
                kept + all * 16,
                kept + all * 58,
                kept + 2 * last * (76 + 32),
            ]
        );
        assert_eq!((PEAKS[5], PEAKS[3]), (29_488_131, 29_526_310));
        assert_eq!(largest(PEAKS), PEAKS[3]);
    }
}
