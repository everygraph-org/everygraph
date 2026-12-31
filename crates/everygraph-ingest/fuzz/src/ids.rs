// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The identifier dictionary on untrusted sections (`docs/spec/eg-ids.md`): reading their types,
//! planning to open them, opening them, checking them and every look-up end in a value or an error,
//! never in a panic, and a node found is one of the graph. What is planned is what opening them
//! takes of the ledger and holds of it, and the types read alone are those of the open dictionary.
//!
//! The first byte says how many types of node there are, 0 to 4, where 0 is a graph without types,
//! and what follows describes a valid dictionary, which is then damaged:
//! - a byte for each set: what its identifiers are, and their number;
//! - then four bytes for each damage: the section, the place in it, and the value written there.
//!
//! The sets share their numbers, and the dictionary opens intact before it is damaged.

use std::collections::BTreeMap;

use everygraph_core::{Budget, ByteSource, MemorySource, NodeId};
use everygraph_fuzz_harness::{Linear, Outcome, Target};
use everygraph_ingest::hooks::dictionary_of;
use everygraph_ingest::ids::{
    Batches, BuildOptions, Dictionary, DictionaryError, Found, IdColumnType, KeySource, Keys,
    MemoryScratch, Named, OwnedKey, build_set,
};

/// What builds and holds a dictionary of four sets of at most 64 identifiers.
const LEDGER: u64 = 32 << 20;

pub const TARGET: Target = Target {
    name: "ids",
    run,
    // Work: nodes read, of four sets, before and after the damage.
    work: Linear {
        per_byte: 0,
        fixed: 2 * 4 * 64,
    },
    // Heap: the sections, twice, beside what the ledger counts.
    heap: Linear {
        per_byte: 0,
        fixed: 8 << 20,
    },
    file: None,
};

/// The identifiers `1..=count` of a set, as numbers or as one of three kinds of text.
struct Numbers {
    ends: Vec<usize>,
    text: Vec<u8>,
    ints: Option<Vec<u64>>,
}

impl Numbers {
    fn new(shape: u8) -> Self {
        let numbers = 1..=u64::from(shape >> 2) + 1;
        let mut set = Self {
            ends: Vec::new(),
            text: Vec::new(),
            ints: (shape & 3 == 0).then(|| numbers.clone().collect()),
        };
        for i in numbers {
            let key = match shape & 3 {
                1 => i.to_string(),
                2 => format!("0xf{i:039x}"),
                _ => format!("{i:08x}-0000-4000-8000-000000000000"),
            };
            set.text.extend_from_slice(key.as_bytes());
            set.ends.push(set.text.len());
        }
        set
    }
}

impl KeySource for Numbers {
    fn column(&self) -> IdColumnType {
        match self.ints {
            Some(_) => IdColumnType::UInt { bits: 64 },
            None => IdColumnType::Utf8,
        }
    }

    fn chunks(&self) -> usize {
        1
    }

    fn read_chunk(&self, _: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        let keys = match &self.ints {
            Some(ints) => Keys::UInt(ints),
            None => Keys::Bytes {
                bytes: &self.text,
                first: 0,
                ends: &self.ends,
            },
        };
        f(0, &[keys])
    }
}

type Sections = BTreeMap<String, Vec<u8>>;

/// The sections of a dictionary with a set for each of `shapes`; of a graph without types when
/// `typed` is false.
fn sections(shapes: &[u8], typed: bool) -> Sections {
    let budget = Budget::new(LEDGER);
    let built = shapes.iter().map(|&shape| {
        let keys = Numbers::new(shape);
        let options = BuildOptions::default();
        let built = build_set(&keys, &options, &budget, &MemoryScratch);
        built.expect("a few keys").set
    });
    let names = (0..shapes.len()).map(|at| format!("type-{at}"));
    let names: Vec<_> = names.filter(|_| typed).collect();
    let dict = dictionary_of(&names, built.collect(), &budget, &MemoryScratch).expect("few sets");
    let bytes = |s: &MemorySource<Vec<u8>>| {
        let mut b = vec![0; s.len() as usize];
        s.read_at(0, &mut b).expect("its own length");
        b
    };
    let sections = dict.sections();
    sections
        .map(|(name, s)| (name.into_owned(), bytes(s)))
        .collect()
}

/// Reads the types of `sections`, opens these as is planned, checks them, and reads every node and
/// finds it again.
fn read(sections: &Sections, seen: &mut Outcome) -> Result<(), DictionaryError> {
    let ledger = Budget::new(LEDGER);
    let section = |name: &str| Ok(sections.get(name).map(|b| MemorySource::new(&b[..])));
    let types = Dictionary::types_of(&ledger, section).expect("few types");
    seen.counted(ledger.peak());
    seen.see(&&*types);
    let types: Vec<_> = types.iter().map(|of| (of.name.clone(), of.nodes)).collect();
    let opening = Dictionary::opening(section);
    seen.see(&opening);
    let ledger = Budget::new(LEDGER);
    let dict = Dictionary::open(&ledger, section);
    seen.counted(ledger.peak());
    if let Some((most, _)) = opening {
        assert!(ledger.peak() <= most, "{} of {most}", ledger.peak());
    }
    let dict = dict?;
    assert_eq!(opening, Some((ledger.peak(), ledger.used())));
    let sets = dict.sets().iter();
    let sets = sets.map(|set| (set.name().map(str::to_owned), set.set().len()));
    assert_eq!(types, sets.collect::<Vec<_>>());
    let verified = dict.verify();
    seen.see(&(dict.len(), dict.types().collect::<Vec<_>>(), &verified));
    for set in dict.sets().iter().map(Named::set) {
        let mut ids = (0..set.len()).map(NodeId::new);
        let is_in_it = |id| set.graph_position(id).is_ok_and(|at| at < set.len());
        assert!(ids.all(is_in_it) || verified.is_err());
    }
    for id in (0..dict.len()).map(NodeId::new) {
        seen.work(1);
        let (key, of_type) = (dict.key(id), dict.type_of(id)?);
        seen.see(&(&key, of_type));
        let Ok(key) = key else { continue };
        let text = match of_type {
            Some(name) => format!("{name}:{key}"),
            None => key.to_string(),
        };
        let found = dict.find_text(text.as_bytes());
        seen.see(&found);
        // A name that the damage made one of no UTF-8 is not found by the text that stands for it.
        if verified.is_ok() && !matches!(key, OwnedKey::NotUtf8(_)) {
            assert!(
                matches!(found, Ok(Found::Node(node)) if node == id),
                "{text}: {found:?}"
            );
        }
    }
    verified
}

fn run(bytes: &[u8], seen: &mut Outcome) {
    let Some((&types, rest)) = bytes.split_first() else {
        return;
    };
    let types = usize::from(types % 5);
    let Some((shapes, damage)) = rest.split_at_checked(types.max(1)) else {
        return;
    };
    let mut sections = sections(shapes, types > 0);
    read(&sections, seen).expect("a dictionary just built");
    let names: Vec<_> = sections.keys().cloned().collect();
    for hit in damage.as_chunks::<4>().0 {
        let section = sections.get_mut(&names[usize::from(hit[0]) % names.len()]);
        let section = section.expect("one of its names");
        let at = usize::from(u16::from_le_bytes([hit[1], hit[2]]));
        match section.len() {
            0 => section.push(hit[3]),
            len => section[at % len] = hit[3],
        }
    }
    let damaged = read(&sections, seen);
    seen.see(&damaged.is_ok());
}
