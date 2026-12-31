// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tests of the whole dictionary against a reference computed the obvious way, and
//! against hostile sections.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use everygraph_core::{
    ByteSource, InsufficientBudget, MemoryAccountant, MemoryKind, MemorySource, NodeId, Pages,
    ReadError, Rounding, widen,
};
use everygraph_io::faults::{FaultPlan, Faults, Faulty};
use proptest::prelude::*;

use super::dict::{held_by, index_of, read_index};
use super::kind::MAX_FIXED_WIDTH;
use super::*;
use everygraph_core::Budget;

/// The options of a dictionary of keys of `kind`.
fn of_kind(kind: KeyKind) -> BuildOptions {
    BuildOptions {
        kind: Some(kind),
        ..BuildOptions::default()
    }
}

/// One identifier as the tests hold it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum In {
    Int(i64),
    UInt(u64),
    Bytes(Vec<u8>),
}

impl In {
    fn key(&self) -> Key<'_> {
        match self {
            Self::Int(v) => Key::Int(*v),
            Self::UInt(v) => Key::UInt(*v),
            Self::Bytes(b) => Key::Bytes(b),
        }
    }
}

fn text(s: impl Into<String>) -> In {
    In::Bytes(s.into().into_bytes())
}

/// A column of keys of one type, as an input holds it.
enum Column {
    Int(Vec<i64>),
    UInt(Vec<u64>),
    Bytes(Vec<u8>, Vec<usize>),
}

impl Column {
    fn of<'k>(keys: impl Iterator<Item = &'k In>) -> Self {
        let (mut ints, mut uints) = (Vec::new(), Vec::new());
        let (mut bytes, mut ends) = (Vec::new(), Vec::new());
        for key in keys {
            match key {
                In::Int(v) => ints.push(*v),
                In::UInt(v) => uints.push(*v),
                In::Bytes(b) => {
                    bytes.extend_from_slice(b);
                    ends.push(bytes.len());
                }
            }
        }
        if !ints.is_empty() {
            Self::Int(ints)
        } else if !uints.is_empty() {
            Self::UInt(uints)
        } else {
            Self::Bytes(bytes, ends)
        }
    }

    fn keys(&self) -> Keys<'_> {
        match self {
            Self::Int(keys) => Keys::Int(keys),
            Self::UInt(keys) => Keys::UInt(keys),
            Self::Bytes(bytes, ends) => Keys::Bytes {
                bytes,
                first: 0,
                ends,
            },
        }
    }
}

/// Keys in chunks of `chunk`, in rows of one or two; the position of a key is its index.
struct Listed {
    column: IdColumnType,
    keys: Vec<In>,
    chunk: usize,
}

impl KeySource for Listed {
    fn column(&self) -> IdColumnType {
        self.column
    }

    fn chunks(&self) -> usize {
        self.keys.len().div_ceil(self.chunk)
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        let start = chunk * self.chunk;
        let keys = &self.keys[start..(start + self.chunk).min(self.keys.len())];
        // One batch for keys of one type, else one for each key.
        let type_of = std::mem::discriminant::<In>;
        let one = keys.iter().all(|k| type_of(k) == type_of(&keys[0]));
        let batch = if one { keys.len() } else { 1 };
        for (i, keys) in keys.chunks(batch).enumerate() {
            let columns = if keys.len().is_multiple_of(2) { 2 } else { 1 };
            let columns: Vec<Column> = (0..columns)
                .map(|c| Column::of(keys.iter().skip(c).step_by(columns)))
                .collect();
            let columns: Vec<_> = columns.iter().map(Column::keys).collect();
            f(widen(start + i * batch), &columns)?;
        }
        Ok(())
    }
}

/// A scratch held in memory that counts the writers sealed for each purpose, and their
/// bytes. Once room is [set aside](Scratch::set_aside) for its files, they never hold more:
/// what is written fails the build that its plan counted too little for.
#[derive(Default)]
struct CountingScratch {
    sealed: Mutex<Vec<(&'static str, usize)>>,
    held: Arc<Mutex<Held>>,
}

/// The bytes of the files of a [`CountingScratch`], those set aside for them now, and what was
/// set aside last.
#[derive(Default)]
struct Held {
    files: u64,
    aside: u64,
    last_aside: u64,
}

impl CountingScratch {
    /// The writers sealed for `purpose`.
    fn count(&self, purpose: &str) -> usize {
        let sealed = self.sealed.lock().unwrap();
        sealed.iter().filter(|(p, _)| *p == purpose).count()
    }

    /// The bytes of the writers sealed for `purpose`.
    fn bytes(&self, purpose: &str) -> usize {
        let sealed = self.sealed.lock().unwrap();
        let of = sealed.iter().filter(|(p, _)| *p == purpose);
        of.map(|(_, bytes)| bytes).sum()
    }
}

/// A file of [`CountingScratch`]: its bytes, and what they are for.
struct CountedFile {
    purpose: &'static str,
    bytes: Vec<u8>,
    held: Arc<Mutex<Held>>,
}

impl io::Write for CountedFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (files, aside) = {
            let mut held = self.held.lock().unwrap();
            held.files += widen(bytes.len());
            (held.files, held.aside)
        };
        let written = self.bytes.write(bytes);
        assert!(
            aside == 0 || files <= aside || std::thread::panicking(),
            "{}: the files hold {files} B, and {aside} B were set aside",
            self.purpose,
        );
        written
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AsRef<[u8]> for CountedFile {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for CountedFile {
    fn drop(&mut self) {
        self.held.lock().unwrap().files -= widen(self.bytes.len());
    }
}

impl Scratch for CountingScratch {
    type Source = MemorySource<CountedFile>;
    type Writer = CountedFile;

    fn create(&self, purpose: &'static str) -> io::Result<CountedFile> {
        Ok(CountedFile {
            purpose,
            bytes: Vec::new(),
            held: Arc::clone(&self.held),
        })
    }

    fn seal(&self, file: CountedFile) -> io::Result<Self::Source> {
        let sealed = (file.purpose, file.bytes.len());
        self.sealed.lock().unwrap().push(sealed);
        Ok(MemorySource::new(file))
    }

    fn in_memory(&self) -> Option<u64> {
        Some(self.held.lock().unwrap().files)
    }

    fn set_aside(&self, bytes: u64) -> Result<(), InsufficientBudget> {
        let mut held = self.held.lock().unwrap();
        held.aside = bytes;
        if bytes > 0 {
            held.last_aside = bytes;
        }
        Ok(())
    }
}

/// Whether one worker's table cannot grow to the distinct keys of `keys`, those of
/// `dict`, in `budget`, which gives one worker: a build that succeeds there spilled a
/// table before the end of its pass.
fn spills<S: ByteSource + Sync>(dict: &Set<'_, S>, keys: &[In], budget: u64) -> bool {
    let bytes: usize = match dict.kind().width() {
        Some(width) => usize::try_from(dict.len()).unwrap() * width,
        None => {
            let distinct: std::collections::BTreeSet<&In> = keys.iter().collect();
            let len = |key: &In| match key {
                In::Bytes(b) => b.len(),
                _ => 8,
            };
            distinct.into_iter().map(len).sum()
        }
    };
    let bytes = u64::try_from(bytes).unwrap();
    let grown = table::KeyTable::bytes_for(u64::from(dict.len()), bytes).1;
    build::worker_cap(budget) == 1 && grown > budget
}

/// The ids the dictionary must assign, computed the obvious way (keys that do not fit
/// the kind are left out): normalized key -> id.
fn reference(
    kind: KeyKind,
    column: IdColumnType,
    keys: &[In],
    order: IdOrder,
) -> BTreeMap<Vec<u8>, u32> {
    let mut first: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
    for (pos, k) in keys.iter().enumerate() {
        let mut buf = [0; MAX_FIXED_WIDTH];
        if let Some(norm) = kind.normalize(column, k.key(), &mut buf) {
            first.entry(norm.to_vec()).or_insert(pos);
        }
    }
    let mut sorted: Vec<(Vec<u8>, usize)> = first.into_iter().collect();
    if order.resolve(kind) == IdOrder::FirstAppearance {
        sorted.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    }
    sorted
        .into_iter()
        .enumerate()
        .map(|(i, (k, _))| (k, u32::try_from(i).unwrap()))
        .collect()
}

/// Checks every key and every id of `dict` against the reference.
fn check<S: ByteSource + Sync>(
    dict: &Set<'_, S>,
    column: IdColumnType,
    keys: &[In],
    order: IdOrder,
) {
    let kind = dict.kind();
    let expected = reference(kind, column, keys, order);
    assert_eq!(
        u64::from(dict.len()),
        u64::try_from(expected.len()).unwrap()
    );
    for k in keys {
        let mut buf = [0; MAX_FIXED_WIDTH];
        let Some(norm) = kind.normalize(column, k.key(), &mut buf) else {
            assert_eq!(dict.lookup(k.key()).unwrap(), None);
            continue;
        };
        let id = expected[norm];
        assert_eq!(
            dict.lookup(k.key()).unwrap(),
            Some(NodeId::new(id)),
            "{k:?}"
        );
        assert_eq!(dict.id_of_member(k.key()).unwrap(), Some(NodeId::new(id)));
    }
    let mut out = Vec::new();
    for (norm, &id) in &expected {
        dict.normalized_key(NodeId::new(id), &mut out).unwrap();
        assert_eq!(&out, norm);
        assert_eq!(
            dict.key(NodeId::new(id)).unwrap(),
            kind.render(column, norm)
        );
        assert_eq!(dict.graph_position(NodeId::new(id)).unwrap(), id);
    }
    assert!(matches!(
        dict.key(NodeId::new(dict.len())),
        Err(DictionaryError::UnknownId(_))
    ));
    dict.verify().unwrap();
}

fn build_all<'a, Sc: Scratch>(
    column: IdColumnType,
    keys: &[In],
    options: BuildOptions,
    budget: &'a Budget,
    scratch: &'a Sc,
) -> Built<'a, Sc::Source> {
    let source = Listed {
        column,
        keys: keys.to_vec(),
        chunk: 97,
    };
    build_set(&source, &options, budget, scratch).unwrap()
}

fn build<'a, Sc: Scratch>(
    column: IdColumnType,
    keys: &[In],
    options: BuildOptions,
    budget: &'a Budget,
    scratch: &'a Sc,
) -> Set<'a, Sc::Source> {
    build_all(column, keys, options, budget, scratch).set
}

/// Sections by name.
type Sections = BTreeMap<&'static str, Vec<u8>>;

/// Every section's bytes, by name.
fn section_bytes<S: ByteSource>(dict: &Set<'_, S>) -> Vec<(&'static str, Vec<u8>)> {
    dict.sections()
        .map(|(name, s)| {
            let mut b = vec![0; usize::try_from(s.len()).unwrap()];
            s.read_at(0, &mut b).unwrap();
            (name, b)
        })
        .collect()
}

fn open_bytes<'a>(
    bytes: &Sections,
    budget: &'a Budget,
) -> Result<Set<'a, MemorySource<Vec<u8>>>, DictionaryError> {
    Set::open(budget, |name| {
        Ok(bytes.get(name).map(|b| MemorySource::new(b.clone())))
    })
}

fn reopen<'a>(
    dict: &Set<'_, MemorySource<Vec<u8>>>,
    budget: &'a Budget,
) -> Set<'a, MemorySource<Vec<u8>>> {
    open_bytes(&section_bytes(dict).into_iter().collect(), budget).unwrap()
}

fn splitmix(z: u64) -> u64 {
    everygraph_oracle::rng::SplitMix64::new(z).next_u64()
}

/// Ethereum-like addresses: `distinct` of them, drawn `len` times, some in upper case.
fn addresses(distinct: u64, len: u64) -> Vec<In> {
    (0..len)
        .map(|i| {
            let a = splitmix(i) % distinct;
            let mut s = format!(
                "0x{:016x}{:016x}{:08x}",
                splitmix(a),
                splitmix(a + 1),
                splitmix(a + 2) >> 32
            );
            if i % 3 == 0 {
                s = s.to_ascii_uppercase().replacen("0X", "0x", 1);
            }
            text(s)
        })
        .collect()
}

/// URL-like user names of varying length.
fn users(distinct: u64, len: u64) -> Vec<In> {
    let sites = [
        "https://twitter.com/",
        "https://github.com/",
        "https://t.me/",
    ];
    (0..len)
        .map(|i| {
            let a = splitmix(i ^ 77) % distinct;
            text(format!(
                "{}user{}",
                sites[usize::try_from(a % 3).unwrap()],
                a
            ))
        })
        .collect()
}

/// 64 bytes from `seed`.
fn wide(seed: u64) -> Vec<u8> {
    (0..8)
        .flat_map(|j| splitmix(seed * 8 + j).to_le_bytes())
        .collect()
}

const HEX40: KeyKind = KeyKind::Hex {
    prefixed: true,
    digits: 40,
};

#[test]
fn every_kind_and_order_matches_the_reference_and_survives_reopening() {
    let utf8 = IdColumnType::Utf8;
    let cases: Vec<(IdColumnType, Vec<In>, KeyKind)> = vec![
        (utf8, addresses(3000, 9000), HEX40),
        (utf8, users(3000, 9000), KeyKind::Bytes),
        (
            IdColumnType::Int { bits: 64 },
            (0..5000)
                .map(|i| In::Int(i64::try_from(splitmix(i) % 4000).unwrap()))
                .collect(),
            KeyKind::Integers,
        ),
        (
            IdColumnType::Int { bits: 64 },
            (0..5000)
                .map(|i| In::Int(i64::from_ne_bytes(splitmix(i % 1500).to_ne_bytes())))
                .collect(),
            KeyKind::Integers,
        ),
        (
            IdColumnType::UInt { bits: 32 },
            (0..5000).map(|i| In::UInt(splitmix(i) % 100)).collect(),
            KeyKind::Integers,
        ),
        (
            utf8,
            (0..3000)
                .map(|i| text((splitmix(i) % 2000).to_string()))
                .collect(),
            KeyKind::Bytes,
        ),
        (
            utf8,
            (0..3000)
                .map(|i| {
                    let a = splitmix(i) % 1000;
                    text(format!(
                        "{:08x}-{:04x}-{:04X}-{:04x}-{:012x}",
                        a,
                        a % 7,
                        a % 11,
                        a % 13,
                        splitmix(a) >> 16
                    ))
                })
                .collect(),
            KeyKind::Uuid,
        ),
        (
            IdColumnType::FixedBinary { width: 5 },
            (0..3000)
                .map(|i| In::Bytes(splitmix(i % 800).to_le_bytes()[..5].to_vec()))
                .collect(),
            KeyKind::Fixed { width: 5 },
        ),
        (
            utf8,
            // Bitcoin-like: a version byte, 20 bytes and 4 more, in base58.
            (0..3000)
                .map(|i| {
                    let a = splitmix(i) % 900;
                    let mut b = vec![0_u8];
                    for j in 0..3 {
                        b.extend_from_slice(&splitmix(a * 3 + j).to_le_bytes());
                    }
                    b.truncate(25);
                    In::Bytes(super::kind::base58_encode(&b))
                })
                .collect(),
            KeyKind::Base58 { width: 25 },
        ),
        // The widest of each fixed-width kind: 64 bytes.
        (
            IdColumnType::FixedBinary { width: 64 },
            (0..1000).map(|i| In::Bytes(wide(i % 300))).collect(),
            KeyKind::Fixed { width: 64 },
        ),
        (
            utf8,
            (0..1000)
                .map(|i| {
                    let hex: String = wide(i % 300).iter().map(|b| format!("{b:02x}")).collect();
                    text(hex)
                })
                .collect(),
            KeyKind::Hex {
                prefixed: false,
                digits: 128,
            },
        ),
        (
            utf8,
            (0..1000)
                .map(|i| In::Bytes(super::kind::base58_encode(&wide(i % 300))))
                .collect(),
            KeyKind::Base58 { width: 64 },
        ),
    ];
    for (column, keys, kind) in &cases {
        for order in [
            IdOrder::Natural,
            IdOrder::FirstAppearance,
            IdOrder::SortedKey,
        ] {
            let budget = Budget::new(1 << 30);
            let options = BuildOptions::default().with_order(order);
            let built = build_all(*column, keys, options, &budget, &MemoryScratch);
            let dict = built.set;
            assert_eq!(built.invalid.count, 0);
            assert_eq!(dict.kind(), *kind);
            assert_eq!(dict.order(), order.resolve(*kind));
            check(&dict, *column, keys, order);
            let again = reopen(&dict, &budget);
            check(&again, *column, keys, order);
            assert_eq!(section_bytes(&again), section_bytes(&dict));
            drop((dict, again));
            assert_eq!(budget.available(), budget.limit(), "everything released");
        }
    }
}

#[test]
fn hexadecimal_keys_are_found_in_any_case_and_come_back_lowercase_with_0x() {
    let keys = vec![
        text("0XAbCdEf0123456789abcdef0123456789ABCDEF01"),
        text("0x00000000000000000000000000000000000000ff"),
    ];
    let budget = Budget::new(1 << 28);
    let dict = build(
        IdColumnType::Utf8,
        &keys,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let id = dict
        .lookup(Key::from("0xABCDEF0123456789ABCDEF0123456789ABCDEF01"))
        .unwrap()
        .unwrap();
    assert_eq!(id, NodeId::new(0));
    assert_eq!(
        dict.key(id).unwrap(),
        OwnedKey::Text("0xabcdef0123456789abcdef0123456789abcdef01".into())
    );
    assert_eq!(
        dict.lookup(Key::from("abcdef0123456789abcdef0123456789abcdef01"))
            .unwrap(),
        None
    );
    assert_eq!(
        dict.lookup(Key::from("0x10000000000000000000000000000000000000ff"))
            .unwrap(),
        None
    );
    assert_eq!(dict.lookup(Key::Int(5)).unwrap(), None);
}

/// A value that does not fit the kind given is an invalid row, and does not change the identity
/// of the other nodes. Of a kind that was not given, it makes every key be as it is written.
#[test]
fn a_stray_key_is_an_invalid_row_of_the_kind_given_and_changes_no_other_node() {
    let clean = addresses(150_000, 200_000);
    let budget = Budget::new(1 << 30);
    let reference = build(
        IdColumnType::Utf8,
        &clean,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let mut dirty = clean.clone();
    dirty.insert(5000, text("0x"));
    dirty.push(text("not-an-address"));
    // Each is an invalid row, also one that is as the key before it in its column.
    dirty.extend([text(""), text(""), text("")]);
    let built = build_all(
        IdColumnType::Utf8,
        &dirty,
        of_kind(HEX40),
        &budget,
        &MemoryScratch,
    );
    assert_eq!(built.set.kind(), HEX40);
    assert_eq!(built.set.len(), reference.len());
    assert_eq!(built.invalid.count, 5);
    let positions: Vec<u64> = built.invalid.first.iter().map(|k| k.position).collect();
    assert_eq!(positions, [5000, 200_001, 200_002, 200_003, 200_004]);
    assert_eq!(built.invalid.first[0].key, "0x");
    assert_eq!(built.invalid.too_long, 0);
    check(&built.set, IdColumnType::Utf8, &dirty, IdOrder::Natural);
    // `ids="string"` keeps every key as text: case matters, nothing is invalid.
    let as_text = build_all(
        IdColumnType::Utf8,
        &dirty,
        of_kind(KeyKind::Bytes),
        &budget,
        &MemoryScratch,
    );
    assert_eq!(as_text.set.kind(), KeyKind::Bytes);
    assert_eq!(as_text.invalid.count, 0);
    assert!(as_text.set.len() > reference.len());
    // As one that is met only after the sample does.
    let late = [&clean[..], &dirty].concat();
    let [found, given] = [None, Some(KeyKind::Bytes)].map(|kind| {
        let options = BuildOptions {
            kind,
            ..BuildOptions::default()
        };
        build_all(IdColumnType::Utf8, &late, options, &budget, &MemoryScratch)
    });
    assert_eq!(found.invalid.count, 0);
    assert_eq!(section_bytes(&found.set), section_bytes(&given.set));
    drop((found, given));
    // But a key longer than any kind takes, which is told from one that does not fit.
    let long = |bytes| text("k".repeat(bytes));
    let most = [text("a"), long(MAX_KEY_BYTES), long(MAX_KEY_BYTES + 1)];
    let as_text = build_all(
        IdColumnType::Utf8,
        &most,
        of_kind(KeyKind::Bytes),
        &budget,
        &MemoryScratch,
    );
    assert_eq!(as_text.set.len(), 2);
    let invalid = &as_text.invalid;
    assert_eq!((invalid.count, invalid.too_long), (1, 1));
    assert_eq!(invalid.first[0].position, 2);
    assert!(invalid.first[0].too_long && !built.invalid.first[0].too_long);
    // A kind that cannot hold the column is refused.
    let source = Listed {
        column: IdColumnType::Utf8,
        keys: dirty,
        chunk: 100,
    };
    let options = of_kind(KeyKind::Fixed { width: 3 });
    assert!(matches!(
        build_set(&source, &options, &budget, &MemoryScratch),
        Err(DictionaryError::Unsupported(_))
    ));
}

/// A set says the bytes that are reserved for it, also where the largest of its integers is not the
/// last that its bitmap has room for: that is reserved in whole containers. It kills a count of the
/// words that the bitmap keeps, with which the plan of the next type of node counted too little.
#[test]
fn a_set_of_dense_integers_says_the_bytes_that_are_reserved_for_it() {
    for last in [1_u64 << 16, 100_000, (2 << 16) - 1] {
        let keys: Vec<In> = (0..=last).map(In::UInt).collect();
        let budget = Budget::new(64 << 20);
        let dict = build(
            IdColumnType::UInt { bits: 64 },
            &keys,
            BuildOptions::default(),
            &budget,
            &MemoryScratch,
        );
        assert!(dict.sections().any(|(name, _)| name == "ids.dense"));
        let reserved = budget.limit() - budget.available();
        assert_eq!(dict.resident_bytes(), reserved, "0 to {last}");
    }
}

/// The page tables of what a set maps are reserved with it, and are no part of what it holds in
/// memory: the plan of a build that goes on from a kept dictionary counts them beside that.
#[cfg(feature = "native")]
#[test]
fn a_set_says_the_page_tables_of_what_it_maps_apart() {
    let keys: Vec<In> = (0..100_000_u64).map(In::UInt).collect();
    let budget = Budget::new(64 << 20);
    let mut dict = build(
        IdColumnType::UInt { bits: 64 },
        &keys,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let resident = dict.resident_bytes();
    assert_eq!(dict.reserved_bytes(), resident);
    let sections = dict.sections().map(|(_, section)| section.len()).sum();
    let tables = everygraph_core::page_tables(sections);
    assert!(tables > 0);
    dict.map().unwrap();
    assert_eq!(dict.resident_bytes(), resident);
    assert_eq!(dict.reserved_bytes(), resident + tables);
    assert_eq!(budget.limit() - budget.available(), resident + tables);
}

/// 309 unsigned keys drawn from 0..3·10^9 are not dense; under a
/// 64 MiB budget they build through the hash function, with a small resident part.
#[test]
fn sparse_integers_below_2_to_the_32_take_the_hashed_form() {
    let keys: Vec<In> = (0..309)
        .map(|i| In::UInt(splitmix(i) % 3_000_000_000))
        .collect();
    let budget = Budget::new(64 << 20);
    let dict = build(
        IdColumnType::UInt { bits: 64 },
        &keys,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    assert!(dict.sections().any(|(name, _)| name == "ids.parts"));
    assert!(dict.sections().all(|(name, _)| name != "ids.dense"));
    assert!(dict.resident_bytes() < 1 << 16, "{}", dict.resident_bytes());
    assert!(budget.peak() < 32 << 20, "{}", budget.peak());
    check(
        &dict,
        IdColumnType::UInt { bits: 64 },
        &keys,
        IdOrder::Natural,
    );
}

/// Dense keys keep the bitmap; the same keys with the bitmap turned off get the same
/// ids through the hash function; a key of 2^32 or more sends the build to the hashed
/// form.
#[test]
fn dense_integers_keep_the_bitmap_and_the_same_ids_either_way() {
    let u = IdColumnType::UInt { bits: 64 };
    let keys: Vec<In> = (0..50_000)
        .map(|i| In::UInt(splitmix(i) % 100_000))
        .collect();
    let budget = Budget::new(1 << 30);
    let dense = build(u, &keys, BuildOptions::default(), &budget, &MemoryScratch);
    assert!(dense.sections().any(|(name, _)| name == "ids.dense"));
    let options = BuildOptions {
        dense: false,
        ..BuildOptions::default()
    };
    let hashed = build(u, &keys, options, &budget, &MemoryScratch);
    assert!(hashed.sections().any(|(name, _)| name == "ids.parts"));
    for k in &keys {
        assert_eq!(
            dense.lookup(k.key()).unwrap(),
            hashed.lookup(k.key()).unwrap()
        );
    }
    check(&dense, u, &keys, IdOrder::Natural);
    let mut wide = keys.clone();
    wide.push(In::UInt(1 << 40));
    let built = build(u, &wide, BuildOptions::default(), &budget, &MemoryScratch);
    assert!(built.sections().any(|(name, _)| name == "ids.parts"));
    check(&built, u, &wide, IdOrder::Natural);
    // The rule itself: at most 64 bits of bitmap per key.
    assert!(build::dense_enough(10, Some(639)));
    assert!(!build::dense_enough(10, Some(640)));
    assert!(build::dense_enough(0, None));
}

/// The section bytes of a build — and so every id — are the same under any budget,
/// and a small budget really spills.
#[test]
fn ids_do_not_depend_on_the_budget_and_a_small_budget_spills() {
    let utf8 = IdColumnType::Utf8;
    for (keys, order) in [
        (addresses(160_000, 200_000), IdOrder::FirstAppearance),
        (addresses(160_000, 200_000), IdOrder::SortedKey),
        (users(160_000, 200_000), IdOrder::SortedKey),
        (users(160_000, 200_000), IdOrder::FirstAppearance),
    ] {
        let options = BuildOptions::default().with_order(order);
        let big = Budget::new(1 << 32);
        let big_scratch = CountingScratch::default();
        let reference_dict = build(utf8, &keys, options, &big, &big_scratch);
        check(&reference_dict, utf8, &keys, order);
        let reference = section_bytes(&reference_dict);
        let budget = 12 << 20;
        let small = Budget::new(budget);
        let scratch = CountingScratch::default();
        let dict = build(utf8, &keys, options, &small, &scratch);
        // Byte-identical sections: every id, key and slot is the same.
        assert_eq!(section_bytes(&dict), reference, "{order:?}");
        assert!(small.peak() <= budget);
        // Tables spilled under pressure: the number of workers follows the budget, not
        // the threads, and the one worker of this budget cannot hold the keys.
        assert!(spills(&dict, &keys, budget), "{order:?}");
        // However many runs a worker spills, it makes one file of runs and one of
        // their sample.
        for (scratch, budget) in [(&scratch, budget), (&big_scratch, big.limit())] {
            for purpose in ["id dictionary run", "id dictionary sample"] {
                let files = u64::try_from(scratch.count(purpose)).unwrap();
                assert!((1..=build::worker_cap(budget)).contains(&files), "{files}");
            }
        }
        assert!(scratch.count("id dictionary order bucket") > 1);
        assert!(scratch.count("id dictionary scatter") > 1);
    }
}

/// A scratch in memory whose working files fail the read that a plan names. The sections
/// of the dictionary do not.
struct FailingScratch(Arc<Faults>);

impl Scratch for FailingScratch {
    type Source = Faulty<MemorySource<CountedFile>>;
    type Writer = CountedFile;

    fn create(&self, purpose: &'static str) -> io::Result<CountedFile> {
        CountingScratch::default().create(purpose)
    }

    fn seal(&self, file: CountedFile) -> io::Result<Self::Source> {
        let faults = if file.purpose == "id dictionary section" {
            Faults::new(FaultPlan::NONE)
        } else {
            Arc::clone(&self.0)
        };
        Ok(Faulty::sharing(MemorySource::new(file), faults))
    }
}

/// A read that fails says which file it was of. Each read of a working file of a build
/// (the index of a run, its records, a sample, an order bucket, a range of the scatter),
/// failed in turn, ends the build in `ScratchRead`. Each read of a section, failed in
/// turn while a dictionary is opened and a key looked up both ways, ends in `Read`.
#[test]
fn a_failed_read_is_of_the_scratch_or_of_a_section() {
    let keys = users(3_000, 4_000);
    let budget = Budget::new(1 << 30);
    let source = Listed {
        column: IdColumnType::Utf8,
        keys: keys.clone(),
        chunk: 512,
    };
    let options = BuildOptions::default();
    let mut reads = 0;
    loop {
        let scratch = FailingScratch(Faults::new(FaultPlan::at(reads)));
        let built = build_set(&source, &options, &budget, &scratch).map(drop);
        if scratch.0.failed().is_none() {
            built.expect("a build with no failed read");
            break;
        }
        assert!(
            matches!(built, Err(DictionaryError::ScratchRead(_))),
            "read {reads} of the scratch: {built:?}"
        );
        assert!(caused_by::<ReadError>(&built.unwrap_err()));
        reads += 1;
    }
    assert!(reads > 0, "no read of the scratch failed");

    let dict = build(IdColumnType::Utf8, &keys, options, &budget, &MemoryScratch);
    let sections: Sections = section_bytes(&dict).into_iter().collect();
    let mut reads = 0;
    loop {
        let faults = Faults::new(FaultPlan::at(reads));
        let section = |name: &str| {
            let bytes = sections.get(name).map(|b| MemorySource::new(b.clone()));
            Ok(bytes.map(|bytes| Faulty::sharing(bytes, Arc::clone(&faults))))
        };
        let looked = Set::open(&budget, section).and_then(|dict| {
            let id = dict.lookup(keys[0].key())?.expect("a key of the input");
            dict.key(id).map(drop)
        });
        if faults.failed().is_none() {
            looked.expect("a look-up with no failed read");
            break;
        }
        assert!(
            matches!(looked, Err(DictionaryError::Read(_))),
            "read {reads} of a section: {looked:?}"
        );
        assert!(caused_by::<ReadError>(&looked.unwrap_err()));
        reads += 1;
    }
    assert!(reads > 0, "no read of a section failed");
}

/// Whether the cause of `error` ([`std::error::Error::source`]) is an `E`: what a caller
/// that walks the chain names.
fn caused_by<E: std::error::Error + 'static>(error: &DictionaryError) -> bool {
    std::error::Error::source(error).is_some_and(<dyn std::error::Error>::is::<E>)
}

#[test]
fn a_budget_that_cannot_hold_the_work_is_refused() {
    let keys = addresses(1000, 2000);
    let budget = Budget::new(4096);
    let source = Listed {
        column: IdColumnType::Utf8,
        keys,
        chunk: 100,
    };
    let err = build_set(&source, &BuildOptions::default(), &budget, &MemoryScratch).unwrap_err();
    assert!(matches!(err, DictionaryError::Budget(_)), "{err}");
    assert!(caused_by::<InsufficientBudget>(&err));
    assert_eq!(budget.available(), budget.limit());
}

#[test]
fn reaching_2_to_the_32_nodes_is_refused_naming_the_issue() {
    assert!(check_node_count((1 << 32) - 1).is_ok());
    let err = check_node_count(1 << 32).unwrap_err();
    let message = err.to_string();
    assert!(
        message.contains("#500") && message.contains("4294967296"),
        "{message}"
    );
}

#[test]
fn an_empty_input_gives_an_empty_dictionary() {
    let budget = Budget::new(1 << 24);
    for column in [IdColumnType::Utf8, IdColumnType::Int { bits: 32 }] {
        let dict = build(
            column,
            &[],
            BuildOptions::default(),
            &budget,
            &MemoryScratch,
        );
        assert!(dict.is_empty());
        assert_eq!(dict.lookup(Key::from("x")).unwrap(), None);
        assert_eq!(dict.lookup(Key::Int(0)).unwrap(), None);
        let again = reopen(&dict, &budget);
        assert!(again.is_empty());
    }
}

/// A renumbering's scatters take ranges of a third of its task: 165,000 keys of a split
/// dictionary renumber within 2 MiB, where a task is 1 MiB and each of the 4-byte ids'
/// scatters makes 4 ranges of 349,525 bytes (a write buffer of 64 KiB each, one range
/// placed at a time in about 600 KB). Ranges of 4,096 keys, the least a range takes,
/// would need 41 write buffers (2.6 MiB); ranges of 3 MiB, one range placed in 2.1 MB.
#[test]
fn a_renumbering_takes_ranges_that_fit_its_budget() {
    let keys = addresses(1 << 18, 1 << 18);
    let options = BuildOptions::default();
    let building = Budget::new(1 << 30);
    let dict = build(
        IdColumnType::Utf8,
        &keys,
        options,
        &building,
        &MemoryScratch,
    );
    let n = dict.len();
    assert!(n > 160_000, "{n}");
    let perm: Vec<u32> = (0..n).map(|i| (i + 1) % n).collect();
    let budget = Budget::new(2 << 20);
    let renumbered = dict.renumber(&perm, &MemoryScratch, &budget);
    assert!(renumbered.is_ok(), "{:?}", renumbered.err());
}

#[test]
fn renumbering_changes_ids_and_keeps_keys_and_graph_order() {
    let cases = [
        (IdColumnType::Utf8, users(2000, 5000)),
        (IdColumnType::Utf8, addresses(2000, 5000)),
        (
            IdColumnType::UInt { bits: 64 },
            (0..5000).map(|i| In::UInt(splitmix(i) % 3000)).collect(),
        ),
    ];
    for (column, keys) in &cases {
        let budget = Budget::new(1 << 30);
        let dict = build(
            *column,
            keys,
            BuildOptions::default(),
            &budget,
            &MemoryScratch,
        );
        let n = dict.len();
        let perm: Vec<u32> = {
            let mut p: Vec<u32> = (0..n).collect();
            p.sort_by_key(|&i| splitmix(u64::from(i)));
            p
        };
        let once = dict.renumber(&perm, &MemoryScratch, &budget).unwrap();
        let perm2: Vec<u32> = (0..n).map(|i| (i + 7) % n).collect();
        let twice = once.renumber(&perm2, &MemoryScratch, &budget).unwrap();
        let reopened = reopen(&twice, &budget);
        for old in 0..n {
            let key = dict.key(NodeId::new(old)).unwrap();
            let new = perm2[usize::try_from(perm[usize::try_from(old).unwrap()]).unwrap()];
            for d in [&twice, &reopened] {
                assert_eq!(d.key(NodeId::new(new)).unwrap(), key);
                assert_eq!(d.graph_position(NodeId::new(new)).unwrap(), old);
            }
            let k = keys
                .iter()
                .find(|k| dict.lookup(k.key()).unwrap() == Some(NodeId::new(old)))
                .unwrap();
            assert_eq!(twice.lookup(k.key()).unwrap(), Some(NodeId::new(new)));
        }
        assert!(matches!(
            dict.renumber(
                &vec![0; usize::try_from(n).unwrap()],
                &MemoryScratch,
                &budget
            ),
            Err(DictionaryError::InvalidPermutation)
        ));
        assert!(matches!(
            dict.renumber(&[0], &MemoryScratch, &budget),
            Err(DictionaryError::InvalidPermutation)
        ));
    }
}

#[test]
fn prefix_search_agrees_with_a_scan() {
    let keys = users(5000, 8000);
    let budget = Budget::new(1 << 30);
    let dict = build(
        IdColumnType::Utf8,
        &keys,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let mut all: Vec<(Vec<u8>, NodeId)> = (0..dict.len())
        .map(|i| {
            let mut k = Vec::new();
            dict.normalized_key(NodeId::new(i), &mut k).unwrap();
            (k, NodeId::new(i))
        })
        .collect();
    all.sort();
    for prefix in [
        &b"https://github.com/user1"[..],
        b"https://t.me/",
        b"zzz",
        b"",
        b"https://twitter.com/user49",
    ] {
        let expected: Vec<NodeId> = all
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(_, id)| *id)
            .take(50)
            .collect();
        assert_eq!(
            dict.prefix_search(prefix, 50).unwrap(),
            expected,
            "{prefix:?}"
        );
    }
    assert!(dict.resident_bytes() > 0);
    let hex = build(
        IdColumnType::Utf8,
        &addresses(10, 10),
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    assert!(matches!(
        hex.prefix_search(b"0x", 1),
        Err(DictionaryError::Unsupported(_))
    ));
}

/// Writes `value` as little-endian `u64`s over a section.
fn fill_u64(bytes: &mut [u8], from: usize, value: u64) {
    for c in bytes[from..].chunks_exact_mut(8) {
        c.copy_from_slice(&value.to_le_bytes());
    }
}

fn fill_u32(bytes: &mut [u8], value: u32) {
    for c in bytes.chunks_exact_mut(4) {
        c.copy_from_slice(&value.to_le_bytes());
    }
}

/// Every look-up of every key and every id, which must end in a value or an error,
/// never an abort, and never in an id at or above `len`.
fn probe<S: ByteSource>(dict: &Set<'_, S>, keys: &[In]) -> Result<(), DictionaryError> {
    probe_lookups(dict, keys)?;
    // Renumbering reads every section too; then the renumbered dictionary is probed.
    let budget = Budget::new(1 << 28);
    let perm: Vec<u32> = (0..dict.len()).rev().collect();
    let renumbered = dict.renumber(&perm, &MemoryScratch, &budget)?;
    probe_lookups(&renumbered, keys)
}

fn probe_lookups<S: ByteSource>(dict: &Set<'_, S>, keys: &[In]) -> Result<(), DictionaryError> {
    for k in keys {
        for id in [dict.lookup(k.key())?, dict.id_of_member(k.key())?]
            .into_iter()
            .flatten()
        {
            assert!(
                id.get() < dict.len(),
                "id {id} for a dictionary of {}",
                dict.len()
            );
        }
    }
    let mut out = Vec::new();
    for id in 0..dict.len() {
        dict.normalized_key(NodeId::new(id), &mut out)?;
        assert!(dict.graph_position(NodeId::new(id))? < dict.len());
    }
    Ok(())
}

/// Hostile files: offsets of 2^40, a truncated key store, ids of
/// `u32::MAX` in every array of ids, a remap outside its part, a huge header. Each is
/// refused when opened or by the look-up that meets it, with an error.
#[test]
fn hostile_sections_are_refused_without_aborting() {
    let budget = Budget::new(1 << 30);
    let utf8 = IdColumnType::Utf8;
    let keys = users(100, 300);
    let split = build(
        utf8,
        &keys,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let ints: Vec<In> = (0..300).map(|i| In::UInt(i % 100)).collect();
    let dense = build(
        IdColumnType::UInt { bits: 64 },
        &ints,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let perm: Vec<u32> = (0..split.len()).rev().collect();
    let renumbered = split.renumber(&perm, &MemoryScratch, &budget).unwrap();
    let dense_perm: Vec<u32> = (0..dense.len()).rev().collect();
    let dense_renumbered = dense
        .renumber(&dense_perm, &MemoryScratch, &budget)
        .unwrap();

    let refused =
        |dict: &Set<'_, MemorySource<Vec<u8>>>, keys: &[In], edit: &dyn Fn(&mut Sections)| {
            let mut bytes: Sections = section_bytes(dict).into_iter().collect();
            edit(&mut bytes);
            let result = open_bytes(&bytes, &budget).and_then(|d| probe(&d, keys));
            assert!(
                matches!(result, Err(DictionaryError::Corrupt(_))),
                "{result:?}"
            );
        };
    // Offsets past their section (2^40), and a key store cut in half.
    refused(&split, &keys, &|b| {
        fill_u64(b.get_mut("ids.key_offsets").unwrap(), 8, 1 << 40);
    });
    refused(&split, &keys, &|b| {
        let k = b.get_mut("ids.keys").unwrap();
        k.truncate(k.len() / 2);
    });
    // Ids of u32::MAX.
    refused(&split, &keys, &|b| {
        fill_u32(b.get_mut("ids.slot_to_id").unwrap(), u32::MAX);
    });
    refused(&renumbered, &keys, &|b| {
        fill_u32(b.get_mut("ids.order").unwrap(), u32::MAX);
    });
    refused(&dense_renumbered, &ints, &|b| {
        fill_u32(b.get_mut("ids.rank_to_id").unwrap(), u32::MAX);
    });
    refused(&dense_renumbered, &ints, &|b| {
        fill_u32(b.get_mut("ids.id_to_rank").unwrap(), u32::MAX);
    });
    // A remap entry outside its part.
    let big = build(
        utf8,
        &users(5000, 5000),
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    refused(&big, &[], &|b| {
        fill_u32(b.get_mut("ids.remap").unwrap(), u32::MAX);
    });
    // A kind that the column cannot have, and a dense form of what is no integers in order: the
    // look-up of a key that the set gives would not find it.
    let says = |at: usize, code: Vec<u8>| {
        move |b: &mut Sections| {
            b.get_mut("ids.header").unwrap()[at..at + code.len()].copy_from_slice(&code);
        }
    };
    let uint = IdColumnType::UInt { bits: 64 };
    refused(&split, &[], &says(16, uint.encode().to_vec()));
    let uuids = [&KeyKind::Uuid.encode()[..], &utf8.encode()].concat();
    refused(&dense, &[], &says(12, uuids));
    refused(&dense, &[], &says(18, vec![1]));
    refused(
        &dense,
        &[],
        &says(16, IdColumnType::Binary.encode().to_vec()),
    );
    // A header of 64 MiB is refused by its length, before it is read.
    refused(&split, &keys, &|b| {
        b.get_mut("ids.header").unwrap().resize(64 << 20, 0);
    });
    let before = budget.available();
    refused(&split, &keys, &|b| {
        b.get_mut("ids.pilots").unwrap().push(0);
    });
    assert_eq!(budget.available(), before);
}

/// A header that gives the keys other names than those they were stored by, which no look-up then
/// finds: an odd number of digits where the first is lost, and a form in lowercase of names in capitals.
#[test]
fn the_check_finds_a_name_that_its_look_up_does_not() {
    let budget = Budget::new(1 << 28);
    let words: Vec<In> = (0..100).map(|i| text(format!("CAFE{i:04}"))).collect();
    let digits = |digits| KeyKind::Hex {
        prefixed: false,
        digits,
    };
    for (keys, at, code) in [
        (addresses(100, 100), 14, vec![39]),
        (words, 48, digits(8).encode().to_vec()),
    ] {
        let options = BuildOptions::default();
        let dict = build(IdColumnType::Utf8, &keys, options, &budget, &MemoryScratch);
        dict.verify().unwrap();
        let mut bytes: Sections = section_bytes(&dict).into_iter().collect();
        bytes.get_mut("ids.header").unwrap()[at..at + code.len()].copy_from_slice(&code);
        let checked = open_bytes(&bytes, &budget).unwrap().verify();
        assert!(matches!(checked, Err(DictionaryError::Corrupt(_))), "{at}");
    }
}

#[test]
fn damaged_sections_are_refused() {
    let budget = Budget::new(1 << 28);
    let dict = build(
        IdColumnType::Utf8,
        &users(100, 200),
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let bytes: Sections = section_bytes(&dict).into_iter().collect();
    let open = |edit: &dyn Fn(&mut Sections)| {
        let mut b = bytes.clone();
        edit(&mut b);
        open_bytes(&b, &budget).map(|_| ())
    };
    assert!(open(&|_| {}).is_ok());
    assert!(matches!(
        open(&|b| {
            b.remove("ids.keys");
        }),
        Err(DictionaryError::Corrupt(_))
    ));
    assert!(matches!(
        open(&|b| {
            b.get_mut("ids.slot_to_id").unwrap().pop();
        }),
        Err(DictionaryError::Corrupt(_))
    ));
    assert!(matches!(
        open(&|b| {
            b.get_mut("ids.header").unwrap()[0] = b'X';
        }),
        Err(DictionaryError::Corrupt(_))
    ));
    assert!(matches!(
        open(&|b| {
            b.get_mut("ids.header").unwrap()[60] = 1;
        }),
        Err(DictionaryError::Corrupt(_))
    ));
    // A form in lowercase is of text alone: that of UUIDs, and a column of bytes.
    let with_form = |is_text: bool| {
        let form = KeyKind::Uuid.encode();
        let column = match is_text {
            true => IdColumnType::Utf8,
            false => IdColumnType::Binary,
        };
        let edited = open(&|b| {
            let header = b.get_mut("ids.header").unwrap();
            header[48..52].copy_from_slice(&form);
            header[12..16].copy_from_slice(&KeyKind::Bytes.encode());
            header[16..18].copy_from_slice(&column.encode());
        });
        edited.err().map(|e| e.to_string())
    };
    let is_refused =
        |said: Option<String>| said.is_some_and(|said| said.contains("a form in lowercase"));
    assert!(!is_refused(with_form(true)) && is_refused(with_form(false)));
    assert!(matches!(
        open(&|b| {
            b.insert("ids.order", vec![0; 4]);
        }),
        Err(DictionaryError::Corrupt(_))
    ));
    assert!(matches!(
        open(&|b| {
            b.get_mut("ids.parts").unwrap()[4] ^= 1;
        }),
        Err(DictionaryError::Corrupt(_))
    ));
    assert_eq!(budget.available(), budget.limit() - dict.resident_bytes());
}

/// Sections that open but give two ids each other's keys: only `verify` reads every
/// key, so only it sees that ids and keys are no longer a bijection.
#[test]
fn verify_finds_ids_and_keys_that_are_not_a_bijection() {
    let budget = Budget::new(1 << 28);
    let dict = build(
        IdColumnType::Utf8,
        &users(100, 200),
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let mut bytes: Sections = section_bytes(&dict).into_iter().collect();
    open_bytes(&bytes, &budget).unwrap().verify().unwrap();
    let ids = bytes.get_mut("ids.slot_to_id").unwrap();
    let (first, second) = ids.split_at_mut(4);
    first.swap_with_slice(&mut second[..4]);
    let swapped = open_bytes(&bytes, &budget).unwrap();
    assert!(matches!(swapped.verify(), Err(DictionaryError::Corrupt(_))));
}

/// The sections of a dictionary of several sets, by name.
type Named = BTreeMap<String, Vec<u8>>;

fn open_named<'a>(
    bytes: &Named,
    budget: &'a Budget,
) -> Result<Dictionary<'a, MemorySource<Vec<u8>>>, DictionaryError> {
    Dictionary::open(budget, |name| {
        Ok(bytes.get(name).map(|b| MemorySource::new(b.clone())))
    })
}

/// Three types whose identifiers share their numbers, one of them a text: `a`, `b` and `c`, with
/// 40, 30 and 50 nodes.
fn three_sets(budget: &Budget) -> Named {
    let ints = |n| (1..=n).map(In::UInt).collect::<Vec<_>>();
    let texts: Vec<In> = (1..=50).map(|i| text(format!("{i}"))).collect();
    let uint = IdColumnType::UInt { bits: 64 };
    let of = |column, keys: &[In]| {
        build(
            column,
            keys,
            BuildOptions::default(),
            budget,
            &MemoryScratch,
        )
    };
    let sets = vec![
        of(uint, &ints(40)),
        of(uint, &ints(30)),
        of(IdColumnType::Utf8, &texts),
    ];
    let names = ["a", "b", "c"].map(str::to_owned);
    let before = budget.used();
    let dict = Dictionary::of_sets(&names, sets, budget, &MemoryScratch).unwrap();
    // What a plan counts for them, beside the sets.
    let held = budget.used() - before;
    assert!((1..=held_by(3)).contains(&held), "{held}");
    let bytes = |s: &MemorySource<Vec<u8>>| {
        let mut b = vec![0; usize::try_from(s.len()).unwrap()];
        s.read_at(0, &mut b).unwrap();
        b
    };
    dict.sections()
        .map(|(name, s)| (name.into_owned(), bytes(s)))
        .collect()
}

#[test]
fn three_sets_that_share_their_numbers_are_written_and_read() {
    let budget = Budget::new(1 << 28);
    let bytes = three_sets(&budget);
    let before = budget.available();
    let dict = open_named(&bytes, &budget).unwrap();
    assert_eq!(dict.len(), 120);
    assert_eq!(dict.types().collect::<Vec<_>>(), ["a", "b", "c"]);
    let number = |i: u32| In::UInt(u64::from(i));
    for (name, first, nodes) in [("a", 0, 40), ("b", 40, 30), ("c", 70, 50)] {
        for i in 1..=nodes {
            let node = NodeId::new(first + i - 1);
            let of_type = dict.of_type(name).unwrap();
            let key = format!("{i}");
            assert_eq!(
                of_type.lookup(Key::Bytes(key.as_bytes())).unwrap(),
                Some(node)
            );
            let typed = format!("{name}:{i}");
            assert_eq!(dict.find_text(typed.as_bytes()).unwrap(), Found::Node(node));
            assert_eq!(dict.type_of(node).unwrap(), Some(name));
            let expected = match name {
                "c" => OwnedKey::Text(key),
                _ => OwnedKey::UInt(u64::from(i)),
            };
            assert_eq!(dict.key(node).unwrap(), expected);
        }
    }
    let several = |names: &[&str]| Found::Several(names.iter().map(|&n| n.to_owned()).collect());
    assert_eq!(dict.find_text(b"30").unwrap(), several(&["a", "b", "c"]));
    assert_eq!(dict.find_text(b"40").unwrap(), several(&["a", "c"]));
    assert_eq!(
        dict.find_text(b"50").unwrap(),
        Found::Node(NodeId::new(119))
    );
    assert_eq!(dict.find_text(b"51").unwrap(), Found::Unknown);
    assert_eq!(dict.find_text(b"b:31").unwrap(), Found::Unknown);
    // An integer is the text of its digits in a set of texts, so it names what they name.
    for i in [0, 30, 31, 41, 51] {
        let digits = i.to_string();
        assert_eq!(
            dict.find(number(i).key()).unwrap(),
            dict.find_text(digits.as_bytes()).unwrap(),
            "{i}"
        );
    }
    assert_eq!(dict.find(number(31).key()).unwrap(), several(&["a", "c"]));
    assert!(matches!(
        dict.key(NodeId::new(120)),
        Err(DictionaryError::UnknownId(_))
    ));
    dict.verify().unwrap();
    // What it is planned to take is what it takes.
    let section = |name: &str| Ok(bytes.get(name).map(|b| MemorySource::new(b.clone())));
    let (_, held) = Dictionary::opening(section).unwrap();
    assert_eq!(before - budget.available(), held);
}

/// A section longer than any list of sets, or than one of the number of sets that it says, is
/// refused by its length: no reader takes a byte of the budget for it, nor reads past its head.
#[test]
fn a_list_of_sets_is_as_long_as_its_sets() {
    /// The head of a list of this many sets, and then bytes that nobody may read.
    struct Long(u32, u64);

    impl ByteSource for Long {
        fn len(&self) -> u64 {
            self.1
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
            assert_eq!((offset, buf.len()), (0, 16), "past the head");
            let mut head = index_of(&[("a", 1)]).unwrap();
            head[12..16].copy_from_slice(&self.0.to_le_bytes());
            buf.copy_from_slice(&head[..16]);
            Ok(())
        }
    }

    let most = u32::try_from(MAX_SETS).unwrap();
    let longest = |sets: u32| 16 + u64::from(sets) * (24 + 255);
    for (sets, len) in [
        (1, longest(1) + 1),
        (1, 39),
        (2, 3 << 30),
        (most, longest(most) + 1),
        (most + 1, longest(most + 1)),
    ] {
        let budget = Budget::new(0);
        let section = |name: &str| Ok((name == "ids.sets").then_some(Long(sets, len)));
        let opened = Dictionary::open(&budget, section);
        assert!(
            matches!(opened, Err(DictionaryError::Corrupt(_))),
            "{sets} {len}: {opened:?}"
        );
        let types = Dictionary::types_of(&budget, section).unwrap();
        assert!(types.is_empty(), "{sets} {len}");
        assert_eq!(Dictionary::opening(section), None);
        assert_eq!(Dictionary::checking(section), None);
    }
    // One that can be so long is refused by the budget, before it is read.
    let budget = Budget::new(longest(most));
    let section = |name: &str| Ok((name == "ids.sets").then_some(Long(most, longest(most))));
    assert!(matches!(
        Dictionary::open(&budget, section),
        Err(DictionaryError::Budget(_))
    ));
    assert!(matches!(
        Dictionary::types_of(&budget, section),
        Err(DictionaryError::Budget(_))
    ));
}

/// A name of a type is any text of 1 to 255 bytes without a control character, `:` and `,`.
#[test]
fn a_type_is_named_with_any_text() {
    let longest = "\u{e9}".repeat(127) + "x";
    for name in [
        "Film noir",
        "Citt\u{e0}",
        "\u{96fb}\u{5f71}",
        "a\\b",
        " ",
        "\"",
        &longest,
    ] {
        assert!(is_type_name(name), "{name:?}");
    }
    let longer = "\u{e9}".repeat(128);
    for name in ["", "a:b", "a,b", "a\tb", "a\u{7f}", "\u{85}", &longer] {
        assert!(!is_type_name(name), "{name:?}");
    }
    // Of a user: `user, film` is two names and a blank that nobody sees.
    assert!(are_types(&["Film noir", "user"]));
    assert!(!are_types(&["user", " film"]));
    assert!(!are_types(&["user\u{a0}", "film"]));
}

/// The list of sets holds the most that there may be, and one more is refused.
#[test]
fn a_list_of_sets_has_its_limit() {
    let names: Vec<String> = (0..MAX_SETS).map(|at| format!("type {at}")).collect();
    let rows: Vec<(&str, u32)> = names.iter().map(|name| (&**name, 2)).collect();
    let mut bytes = index_of(&rows).unwrap();
    let read = read_index(&bytes).unwrap();
    let count = u32::try_from(MAX_SETS).unwrap();
    let last = (names[MAX_SETS - 1].clone(), 2 * (count - 1), 2);
    assert_eq!((read.len(), read.last()), (MAX_SETS, Some(&last)));
    bytes[12..16].copy_from_slice(&(count + 1).to_le_bytes());
    assert!(matches!(
        read_index(&bytes),
        Err(DictionaryError::Corrupt("ids.sets has too many sets"))
    ));
}

/// A set damaged beside sound ones, and a list of sets that says what they are not, are refused
/// when they are opened or by `verify`; the sound ones stand.
#[test]
fn a_damaged_set_of_several_is_found() {
    let budget = Budget::new(1 << 28);
    let bytes = three_sets(&budget);
    let checked = |edit: &dyn Fn(&mut Named)| {
        let mut b = bytes.clone();
        edit(&mut b);
        open_named(&b, &budget).and_then(|dict| dict.verify())
    };
    checked(&|_| {}).unwrap();
    let refused = |edit: &dyn Fn(&mut Named)| {
        let result = checked(edit);
        assert!(
            matches!(result, Err(DictionaryError::Corrupt(_))),
            "{result:?}"
        );
    };
    // Two identifiers of the last set in each other's place.
    refused(&|b| {
        let ids = b.get_mut("ids.2.slot_to_id").unwrap();
        let (first, second) = ids.split_at_mut(4);
        first.swap_with_slice(&mut second[..4]);
    });
    for at in 0..3 {
        refused(&|b| {
            b.remove(&format!("ids.{at}.header"));
        });
    }
    // The first two sets, of 40 and of 30, in each other's place.
    refused(&|b| {
        let other = |name: &str| match name.split_at_checked(6) {
            Some(("ids.0.", part)) => format!("ids.1.{part}"),
            Some(("ids.1.", part)) => format!("ids.0.{part}"),
            _ => name.to_owned(),
        };
        *b = b.iter().map(|(name, s)| (other(name), s.clone())).collect();
    });
    // Any byte of the list but those of the names, which end it.
    let names = bytes[SETS].len() - "abc".len();
    for at in 0..names {
        refused(&|b| b.get_mut(SETS).unwrap()[at] ^= 0x80);
    }
    // One name for two sets, none, and a byte more.
    refused(&|b| b.get_mut(SETS).unwrap()[names] = b'b');
    refused(&|b| b.get_mut(SETS).unwrap()[names] = b':');
    refused(&|b| b.get_mut(SETS).unwrap().push(b'd'));
    refused(&|b| b.get_mut(SETS).unwrap().truncate(names - 1));
    refused(&|b| b.get_mut(SETS).unwrap().truncate(16));
}

/// `verify` returns the error of the first id that fails, in id order, whatever the
/// threads and their schedule. An id out of range in its slot and two ids each in the
/// slot of the other fail with different errors; each case puts its first failure in an
/// earlier range than failures of the other kind.
#[test]
fn verify_returns_the_first_failure_in_id_order_at_any_thread_count() {
    const RANGE: usize = 1 << 14;
    const OUT_OF_RANGE: &str = "an id in a section is not below n";
    const SWAPPED: &str = "the key of an id does not look up to that id";
    let n = 16 * RANGE + 3;
    let budget = Budget::new(1 << 28);
    let keys: Vec<In> = (0..n).map(|i| text(format!("node-{i}"))).collect();
    let dict = build(
        IdColumnType::Utf8,
        &keys,
        BuildOptions::default(),
        &budget,
        &MemoryScratch,
    );
    let sections: Sections = section_bytes(&dict).into_iter().collect();
    let mut slot_of = vec![0; n];
    for (slot, id) in sections["ids.slot_to_id"].chunks_exact(4).enumerate() {
        slot_of[usize::try_from(u32::from_le_bytes(id.try_into().unwrap())).unwrap()] = slot;
    }
    drop(dict);
    let at = |range: usize, offset: usize| range * RANGE + offset;
    // Failures at the first id of every range from the second on fail at about the same
    // time, so the errors of later ranges race the first one.
    let firsts: Vec<usize> = (2..=16).map(|r| at(r, 0)).collect();
    let first_pairs: Vec<(usize, usize)> = (2..=16).map(|r| (at(r, 0), at(r, 1))).collect();
    // The ids whose slot holds one out of range, the pairs of ids whose slots are swapped,
    // and the error expected.
    type Damage<'a> = (&'a [usize], &'a [(usize, usize)], &'a str);
    let cases: [Damage<'_>; 8] = [
        (
            &[at(2, 5)],
            &[(at(5, 1), at(9, 7)), (at(9, 8), n - 1)],
            OUT_OF_RANGE,
        ),
        (
            &[at(5, 1), at(9, 7), n - 1],
            &[(at(2, 5), at(16, 0))],
            SWAPPED,
        ),
        (&[n - 1], &[], OUT_OF_RANGE),
        (&[at(3, 0) - 1], &[(at(3, 0), at(3, 1))], OUT_OF_RANGE),
        (&[at(3, 0)], &[(at(3, 0) - 1, at(10, 0))], SWAPPED),
        (&[], &[(at(0, 0), n - 1)], SWAPPED),
        (&[at(1, 0)], &first_pairs, OUT_OF_RANGE),
        (&firsts, &[(at(1, 0), at(1, 1))], SWAPPED),
    ];
    for (out_of_range, swapped, expected) in cases {
        let mut damaged = sections.clone();
        let ids = damaged.get_mut("ids.slot_to_id").unwrap();
        for &id in out_of_range {
            let at = 4 * slot_of[id];
            ids[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        }
        for &(a, b) in swapped {
            for i in 0..4 {
                ids.swap(4 * slot_of[a] + i, 4 * slot_of[b] + i);
            }
        }
        let dict = open_bytes(&damaged, &budget).unwrap();
        let held = budget.used();
        for threads in [1, 2, 4, 8, 32] {
            for run in 0..5 {
                let threads = std::num::NonZeroUsize::new(threads).unwrap();
                let result = everygraph_core::par::with_threads(threads, || dict.verify()).unwrap();
                assert!(
                    matches!(result, Err(DictionaryError::Corrupt(what)) if what == expected),
                    "{out_of_range:?} {swapped:?} at {threads} threads, run {run}: {result:?}"
                );
                assert_eq!(budget.used(), held, "the check gave its buffers back");
            }
        }
    }
}

/// A digest of every section of builds that spill, printed for
/// [`ids_do_not_depend_on_the_thread_count`], which runs it in child processes with
/// different thread counts. It checks there that the small budget spilled.
#[test]
#[ignore = "run by ids_do_not_depend_on_the_thread_count in a child process"]
fn digest_probe() {
    let keys = addresses(160_000, 200_000);
    let mut digest = 0_u64;
    for budget in [12 << 20, 1 << 30] {
        let budget = Budget::new(budget);
        let scratch = CountingScratch::default();
        let dict = build(
            IdColumnType::Utf8,
            &keys,
            BuildOptions::default(),
            &budget,
            &scratch,
        );
        if budget.limit() < 1 << 24 {
            assert!(
                spills(&dict, &keys, budget.limit()),
                "no spill at {}",
                budget.limit()
            );
        }
        for (name, bytes) in section_bytes(&dict) {
            digest = splitmix(
                digest
                    ^ xxhash_rust::xxh3::xxh3_64(name.as_bytes())
                    ^ xxhash_rust::xxh3::xxh3_64(&bytes),
            );
        }
    }
    let threads = std::env::var("RAYON_NUM_THREADS").unwrap_or_default();
    #[expect(
        clippy::print_stdout,
        reason = "the parent test reads the digest from the output"
    )]
    {
        println!("digest threads={threads} value={digest:016x}");
    }
}

/// Builds succeed, and give the same bytes, at 1, 16 and 128 threads under a 12 MiB
/// budget.
#[test]
fn ids_do_not_depend_on_the_thread_count() {
    let exe = std::env::current_exe().unwrap();
    let mut digests = Vec::new();
    for threads in ["1", "16", "128"] {
        let out = std::process::Command::new(&exe)
            .args([
                "--exact",
                "ids::tests::digest_probe",
                "--ignored",
                "--nocapture",
                "--test-threads",
                "1",
            ])
            .env("RAYON_NUM_THREADS", threads)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let line = stdout
            .lines()
            .find_map(|l| l.find("digest threads=").map(|at| &l[at..]))
            .unwrap_or_else(|| panic!("no digest in {stdout}"));
        assert!(line.contains(&format!("threads={threads} ")), "{line}");
        digests.push(line.rsplit("value=").next().unwrap().to_owned());
    }
    assert!(digests.windows(2).all(|w| w[0] == w[1]), "{digests:?}");
}

/// A thread that holds a worker and asks for another (a reader that would nest a
/// parallel call) never waits for itself: it gets one more from the budget, or a
/// `Budget` error.
#[test]
fn a_thread_holding_a_worker_is_not_made_to_wait_for_itself() {
    let budget = Budget::new(4 << 20);
    let options = BuildOptions::default();
    let c = Collector::new(
        IdColumnType::Utf8,
        KeyKind::Bytes,
        &options,
        &budget,
        &MemoryScratch,
    )
    .unwrap();
    let first = c.worker().unwrap();
    // One worker at this budget: the second comes from what is left of the budget.
    let second = c.worker().unwrap();
    let mut held = vec![first, second];
    let refused = loop {
        match c.worker() {
            Ok(w) => held.push(w),
            Err(e) => break e,
        }
    };
    assert!(matches!(refused, DictionaryError::Budget(_)));
    drop(held);
    // Back on another thread, nothing is held: a worker is idle again.
    std::thread::scope(|s| {
        s.spawn(|| drop(c.worker().unwrap()));
    });
}

/// The input of the threshold tests.
fn threshold_input() -> Vec<In> {
    addresses(60_000, 80_000)
}

/// Whether the threshold input builds under `budget` (bytes), in this process.
fn builds_under(budget: u64) -> bool {
    let source = Listed {
        column: IdColumnType::Utf8,
        keys: threshold_input(),
        chunk: 97,
    };
    let budget = Budget::new(budget);
    let options = BuildOptions::default();
    match build_set(&source, &options, &budget, &MemoryScratch) {
        Ok(_) => true,
        Err(DictionaryError::Budget(_)) => false,
        Err(e) => panic!("{e}"),
    }
}

/// One build under `EVERYGRAPH_PROBE_BUDGET`, for [`success_at_the_threshold_does_not_depend_on_threads_or_runs`].
#[test]
#[ignore = "run by success_at_the_threshold_does_not_depend_on_threads_or_runs in a child process"]
fn threshold_probe() {
    let budget: u64 = std::env::var("EVERYGRAPH_PROBE_BUDGET")
        .unwrap()
        .parse()
        .unwrap();
    let ok = builds_under(budget);
    #[expect(
        clippy::print_stdout,
        reason = "the parent test reads the outcome from the output"
    )]
    {
        println!("outcome={}", if ok { "ok" } else { "refused" });
    }
}

/// Whether a build fits a budget is a function of the budget alone: just below the
/// smallest budget that works, every run at 1, 16 and 128 threads is refused, and at
/// it every run succeeds.
#[test]
fn success_at_the_threshold_does_not_depend_on_threads_or_runs() {
    // The smallest budget that works, to 1 KiB, in this process.
    let (mut lo, mut hi) = (1_u64 << 20, 64_u64 << 20);
    assert!(!builds_under(lo) && builds_under(hi));
    while hi - lo > 1024 {
        let mid = lo + (hi - lo) / 2;
        if builds_under(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let exe = std::env::current_exe().unwrap();
    for threads in ["1", "16", "128"] {
        for _ in 0..3 {
            for (budget, expected) in [(lo, "refused"), (hi, "ok")] {
                let mut command = std::process::Command::new(&exe);
                command
                    .args([
                        "--exact",
                        "ids::tests::threshold_probe",
                        "--ignored",
                        "--nocapture",
                        "--test-threads",
                        "1",
                    ])
                    .env("RAYON_NUM_THREADS", threads)
                    .env("EVERYGRAPH_PROBE_BUDGET", budget.to_string());
                let out = command.output().unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success(),
                    "{stdout}\n{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                let outcome = stdout
                    .lines()
                    .find_map(|l| l.find("outcome=").map(|at| &l[at + 8..]))
                    .unwrap_or_else(|| panic!("no outcome in {stdout}"));
                assert_eq!(
                    outcome.trim(),
                    expected,
                    "{threads} threads, budget {budget}"
                );
            }
        }
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(48))]
    /// Small random inputs of every shape: ids as the reference says.
    #[test]
    fn random_inputs_match_the_reference(
        raw in proptest::collection::vec((0_u64..400, 0_u8..4), 0..600),
        text_keys in any::<bool>(),
        order in prop_oneof![Just(IdOrder::Natural), Just(IdOrder::FirstAppearance), Just(IdOrder::SortedKey)],
    ) {
        let (column, keys): (IdColumnType, Vec<In>) = if text_keys {
            (IdColumnType::Utf8, raw.iter().map(|&(v, f)| text("k".repeat(usize::from(f) + 1) + &v.to_string())).collect())
        } else {
            (IdColumnType::Int { bits: 64 }, raw.iter().map(|&(v, f)| In::Int(i64::try_from(v).unwrap() - if f == 0 { 1000 } else { 0 })).collect())
        };
        let budget = Budget::new(1 << 28);
        let dict = build(column, &keys, BuildOptions::default().with_order(order), &budget, &MemoryScratch);
        check(&dict, column, &keys, order);
    }

    /// Keys of 0 to 1,600 bytes from two letters, so that many share long
    /// prefixes: every key is found; a key changed in one byte (around the
    /// 512-byte reads of a comparison too), one byte longer or one shorter is found only
    /// if it is a key; a prefix search gives what a scan of the sorted keys gives.
    #[test]
    fn long_keys_near_misses_and_prefixes_match_a_scan(
        raw in proptest::collection::vec((0_usize..1600, any::<u64>()), 1..40),
        changes in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
        cuts in proptest::collection::vec((any::<prop::sample::Index>(), any::<prop::sample::Index>(), 0_usize..6), 1..8),
    ) {
        let make = |&(len, bits): &(usize, u64)| -> Vec<u8> {
            (0..len).map(|i| b"ab"[usize::from(bits >> (i % 64) & 1 == 1 && i >= len / 2)]).collect()
        };
        let keys: Vec<In> = raw.iter().map(|r| In::Bytes(make(r))).collect();
        let budget = Budget::new(1 << 28);
        let column = IdColumnType::Binary;
        let dict = build(column, &keys, BuildOptions::default(), &budget, &MemoryScratch);
        check(&dict, column, &keys, IdOrder::Natural);
        let expected = reference(KeyKind::Bytes, column, &keys, IdOrder::Natural);
        let id_of = |k: &[u8]| expected.get(k).map(|&id| NodeId::new(id));
        let mut near = Vec::new();
        for (key, (at, byte)) in expected.keys().zip(changes.iter().cycle()) {
            for pos in [at.index(key.len().max(1)), 511, 512, 513, key.len().saturating_sub(1)] {
                if pos < key.len() {
                    let mut k = key.clone();
                    k[pos] = *byte;
                    near.push(k);
                }
            }
            near.push([key.as_slice(), b"a"].concat());
            near.push(key[..key.len().saturating_sub(1)].to_vec());
        }
        for k in &near {
            prop_assert_eq!(dict.lookup(Key::Bytes(k)).unwrap(), id_of(k));
        }
        let sorted: Vec<&Vec<u8>> = expected.keys().collect();
        for (key, cut, limit) in cuts {
            let key = sorted[key.index(sorted.len())];
            let prefix = &key[..cut.index(key.len() + 1)];
            let scan: Vec<NodeId> = sorted
                .iter()
                .filter(|k| k.starts_with(prefix))
                .take(limit)
                .map(|k| id_of(k).unwrap())
                .collect();
            prop_assert_eq!(dict.prefix_search(prefix, limit).unwrap(), scan);
        }
    }

    /// A cheap fuzz target: random bytes changed anywhere in the sections of small
    /// dictionaries of every form. Opening and every look-up end in a value or an
    /// error — no panic, no abort — and an id found is always below `len`.
    #[test]
    fn opening_and_looking_up_damaged_sections_never_panics(
        case in 0_usize..6,
        edits in proptest::collection::vec((0_usize..11, any::<u32>(), any::<u8>(), 0_u8..3), 1..8),
    ) {
        let budget = Budget::new(1 << 28);
        let utf8 = IdColumnType::Utf8;
        let ints: Vec<In> = (0..120).map(|i| In::UInt(i % 40)).collect();
        let keys = users(40, 120);
        let (column, input) = match case % 3 {
            0 => (utf8, keys),
            1 => (utf8, addresses(40, 120)),
            _ => (IdColumnType::UInt { bits: 64 }, ints),
        };
        let built = build(column, &input, BuildOptions::default(), &budget, &MemoryScratch);
        // Cases 3 to 5: the same, renumbered.
        let dict = if case >= 3 {
            let perm: Vec<u32> = (0..built.len()).map(|i| (i * 7 + 3) % built.len()).collect();
            built.renumber(&perm, &MemoryScratch, &budget).unwrap()
        } else {
            built
        };
        let mut bytes: Sections = section_bytes(&dict).into_iter().collect();
        let names: Vec<&'static str> = bytes.keys().copied().collect();
        for (section, at, value, mode) in edits {
            let name = names[section % names.len()];
            let b = bytes.get_mut(name).unwrap();
            if b.is_empty() {
                continue;
            }
            let at = usize::try_from(at).unwrap() % b.len();
            match mode {
                // A byte.
                0 => b[at] = value,
                // An aligned u32 set to a small value.
                1 if b.len() >= 4 => {
                    let at = (at / 4 * 4).min(b.len() - 4);
                    b[at..at + 4].copy_from_slice(&u32::from(value % 8).to_le_bytes());
                }
                // A u64 copied onto its neighbour (two equal offsets).
                _ if b.len() >= 16 => {
                    let at = (at / 8 * 8).min(b.len() - 16);
                    let word: [u8; 8] = b[at..at + 8].try_into().unwrap();
                    b[at + 8..at + 16].copy_from_slice(&word);
                }
                _ => b[at] = value,
            }
        }
        if let Ok(d) = open_bytes(&bytes, &budget) {
            let _ = probe(&d, &input);
        }
    }
}

/// The lengths of the distinct keys of `keys`, normalized as text.
fn lengths_of(keys: &[In]) -> KeyLengths {
    let mut seen = std::collections::HashSet::new();
    let mut lengths = KeyLengths::default();
    for k in keys {
        if let In::Bytes(b) = k
            && seen.insert(b)
        {
            lengths.add(u64::try_from(b.len()).unwrap());
        }
    }
    lengths
}

/// What the hashed form of keys of `lengths` needs at the least, before its
/// sample is taken.
fn hashed_least(lengths: &KeyLengths) -> Working {
    build::hashed_least(lengths, build::Sampled::Unknown, false, Rounding::NONE)
}

/// Builds the dictionary of `keys` (text, ids in first-appearance order) in exactly the
/// least its model names.
fn builds_in_its_least(keys: Vec<In>) -> Result<(), String> {
    let least = hashed_least(&lengths_of(&keys));
    let budget = Budget::new(least.collecting.max(least.building));
    let source = Listed {
        column: IdColumnType::Utf8,
        keys,
        chunk: 4096,
    };
    let options = of_kind(KeyKind::Bytes);
    build_set(&source, &options, &budget, &MemoryScratch)
        .map(|_| ())
        .map_err(|e| format!("in {least:?}: {e}"))
}

/// A bucket of the ids' order takes the keys of a range of first appearances: the long
/// keys that come first fill the first buckets, beyond their share of the bytes.
#[test]
fn a_dictionary_whose_long_keys_come_first_builds_in_its_least() {
    let long = |n: usize, len: usize| (0..n).map(move |i| text(format!("{i:0>len$}")));
    let short = |n: usize| (0..n).map(|i| text(format!("s{i}")));
    for (n, len, rest) in [(20_000, 501, 180_000), (5_000, 1_001, 295_000)] {
        let keys = long(n, len).chain(short(rest)).collect();
        assert_eq!(
            builds_in_its_least(keys),
            Ok(()),
            "{n} keys of {len} bytes first"
        );
    }
}

/// The buffers of the buckets that the keys are sent to are given back before those of the next
/// pass are taken: with many keys either are more than what one bucket or one unit takes beside
/// them. It fails when the buffers of the next pass are made first.
#[test]
fn a_dictionary_of_many_keys_builds_in_its_least() {
    let keys = (0..800_000).map(|i| text(format!("{i:0>40}"))).collect();
    assert_eq!(builds_in_its_least(keys), Ok(()));
}

/// The lists of the hash function, which grow with its parts (one for about 2^15
/// keys), are inside its reservation at their capacity: the parts, the start of each
/// part's slots, and each part's pilots and remap. Lists grown by doubling would have
/// room for 4 parts where there are 1 or 2, and more than the reservation.
#[test]
fn the_hash_function_is_reserved_at_the_capacity_of_its_lists() {
    let mut parts = Vec::new();
    for n in [20_000, 50_000, 300_000] {
        let budget = Budget::new(1 << 28);
        let dict = build(
            IdColumnType::Utf8,
            &users(n, n + n / 2),
            BuildOptions::default(),
            &budget,
            &MemoryScratch,
        );
        let m = &dict.mphf;
        parts.push(m.parts.len());
        assert_eq!(m.parts.capacity(), m.parts.len(), "{n} keys");
        assert_eq!(m.slot_base.capacity(), m.slot_base.len(), "{n} keys");
        let held = m
            .parts
            .iter()
            .map(|p| p.pilots.capacity() + 4 * p.remap.capacity() + size_of::<mphf::Part>())
            .sum::<usize>()
            + 4 * m.slot_base.capacity();
        assert_eq!(
            dict.reserved_bytes(),
            u64::try_from(held).unwrap(),
            "{n} keys"
        );
    }
    assert_eq!(parts, [1, 2, 8]);
}

/// Keys whose hashes with seed 0 all fall in the first unit of phase B, far beyond its
/// share, are hashed again with the next seed and build in the least the model names:
/// 150,000 keys in 8 units. With the first seed alone the unit's table did not fit
/// ("id dictionary hash function", the purpose of a unit's task).
#[test]
fn keys_whose_hashes_fall_in_one_unit_build_in_their_least() {
    let n = 150_000;
    let bits = mphf::part_bits_for(n).min(hash::FINE_BITS);
    assert_eq!(bits, 3);
    let keys: Vec<In> = (0_u64..)
        .map(|i| format!("k{i}"))
        .filter(|k| hash::top_bits(hash::KeyHash::of(k.as_bytes(), 0).hi, bits) == 0)
        .take(usize::try_from(n).unwrap())
        .map(text)
        .collect();
    assert_eq!(builds_in_its_least(keys), Ok(()));
}

/// A source of keys that records what it is told of them once collected, and refuses
/// its budget there when `refuse` says so.
struct Told {
    keys: Listed,
    told: Mutex<Vec<Collected>>,
    refuse: fn(&Collected) -> bool,
}

impl Told {
    fn new(keys: Vec<In>, refuse: fn(&Collected) -> bool) -> Self {
        Self {
            keys: Listed {
                column: IdColumnType::Utf8,
                keys,
                chunk: 4096,
            },
            told: Mutex::new(Vec::new()),
            refuse,
        }
    }

    /// What it was told first.
    fn first(&self) -> Collected {
        *self.told.lock().unwrap().first().unwrap()
    }

    /// What it was told, as (keys, likely) pairs.
    fn told(&self) -> Vec<(u64, bool)> {
        let told = self.told.lock().unwrap();
        told.iter().map(|c| (c.keys(), c.likely())).collect()
    }
}

impl KeySource for Told {
    fn column(&self) -> IdColumnType {
        self.keys.column()
    }

    fn chunks(&self) -> usize {
        self.keys.chunks()
    }

    fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
        self.told.lock().unwrap().push(*keys);
        if (self.refuse)(keys) {
            return Err(DictionaryError::Budget(InsufficientBudget::new(
                "told",
                keys.keys(),
                0,
            )));
        }
        Ok(())
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        self.keys.read_chunk(chunk, f)
    }
}

/// `n` text keys `k<i>` whose seed-0 hash `keep` accepts.
fn crafted(n: usize, keep: impl Fn(hash::KeyHash) -> bool) -> Vec<In> {
    (0_u64..)
        .map(|i| format!("k{i}"))
        .filter(|k| keep(hash::KeyHash::of(k.as_bytes(), 0)))
        .take(n)
        .map(text)
        .collect()
}

/// A sketch whose keys were chosen against its hash disagrees with the sample, and the
/// keys are read again with the next seed: keys whose seed-0 hash has its top bit set,
/// which the sketch counts as 8,478 of 75,000. When every seed of the sketch disagrees
/// (the top bit set for seeds 0 to 2 too), the source is told what holds whatever the
/// keys, the keys read wherever they fall, and the dictionary is built with the next
/// seed, in the least that names. Each source is told once.
#[test]
fn a_sketch_of_keys_chosen_against_its_hash_is_not_believed() {
    let n = 75_000;
    let top = |h: u64| h >> 63 == 1;
    let source = Told::new(crafted(n, |h| top(h.hi)), |_| false);
    let options = of_kind(KeyKind::Bytes);
    let unlimited = Budget::unlimited();
    let built = build_set(&source, &options, &unlimited, &MemoryScratch).unwrap();
    assert_eq!(built.set.len(), u32::try_from(n).unwrap());
    let told = source.told();
    let n = u64::try_from(n).unwrap();
    assert!(
        matches!(told[..], [(keys, true)] if (n..n + n * 15 / 100).contains(&keys)),
        "{told:?}"
    );
    let every_seed = |k: &In| match k {
        In::Bytes(b) => (0..3).all(|seed| top(hash::KeyHash::of(b, seed).hi)),
        _ => false,
    };
    let keys: Vec<In> = crafted(4 * 15_000, |h| top(h.hi))
        .into_iter()
        .filter(every_seed)
        .collect();
    let read = u64::try_from(keys.len()).unwrap();
    let source = Told::new(keys, |_| false);
    build_set(&source, &options, &unlimited, &MemoryScratch).unwrap();
    assert_eq!(source.told(), [(read, false)]);
    let sure = source.first();
    let budget = Budget::new(sure.needs(Rounding::NONE).1.building);
    build_set(&source, &options, &budget, &MemoryScratch).unwrap();
}

/// Keys chosen against both halves of the seed-0 hash pass the sketch's checks with a
/// count far too low: most have a hash above 2^61 and none of them is in the sample, a
/// few thousand spread below it. In the least the sketch's count names the dictionary
/// fails on its budget, and the source is told again what holds whatever the keys, the
/// keys read wherever they fall: its refusal ends the build, and in the least that
/// names the dictionary is built, the source told the sketch's count alone.
#[test]
fn a_build_that_fails_after_a_sketch_is_told_the_keys_read() {
    let (many, few) = (200_000, 6_000);
    let low = |h: hash::KeyHash| h.hi >> 61 == 0;
    let mut keys = crafted(many, |h| !low(h) && h.lo.trailing_zeros() < 10);
    keys.extend(crafted(few, low));
    let read = lengths_of(&keys).keys();
    let options = of_kind(KeyKind::Bytes);
    let believed = Told::new(keys.clone(), |_| false);
    build_set(&believed, &options, &Budget::unlimited(), &MemoryScratch).unwrap();
    let sketch = believed.first();
    assert!(
        sketch.likely() && sketch.keys() < read / 2,
        "{:?}",
        believed.told()
    );
    let budget = Budget::new(sketch.needs(Rounding::NONE).1.building);
    let source = Told::new(keys.clone(), |c| !c.likely());
    let failed = build_set(&source, &options, &budget, &MemoryScratch);
    assert!(
        matches!(&failed, Err(DictionaryError::Budget(e)) if e.purpose == "told"),
        "{failed:?}"
    );
    assert_eq!(source.told(), [(sketch.keys(), true), (read, false)]);
    let sure = source.told.lock().unwrap()[1];
    assert!(sure.needs(Rounding::NONE).1.building > sketch.needs(Rounding::NONE).1.building);
    let source = Told::new(keys, |_| false);
    let budget = Budget::new(sure.needs(Rounding::NONE).1.building);
    build_set(&source, &options, &budget, &MemoryScratch).unwrap();
    assert_eq!(source.told(), [(sketch.keys(), true)]);
}

/// A source read on four threads, each a chunk at once, that goes on with one when it is
/// told its keys. The first four chunks wait for each other with their first key given: each
/// has a worker of its own then, which none that ends early hands on.
struct Falling {
    told: Told,
    threads: std::sync::atomic::AtomicUsize,
    reads: std::sync::atomic::AtomicUsize,
    all: std::sync::Barrier,
}

impl KeySource for Falling {
    fn column(&self) -> IdColumnType {
        self.told.column()
    }

    fn chunks(&self) -> usize {
        self.told.chunks()
    }

    fn threads(&self) -> Option<std::num::NonZeroUsize> {
        std::num::NonZeroUsize::new(self.threads.load(Ordering::Relaxed))
    }

    fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
        self.threads.store(1, Ordering::Relaxed);
        self.told.collected(keys)
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        let mut waits = self.reads.fetch_add(1, Ordering::Relaxed) < 4;
        self.told.read_chunk(chunk, &mut |pos, keys| {
            f(pos, keys)?;
            if std::mem::take(&mut waits) {
                self.all.wait();
            }
            Ok(())
        })
    }
}

/// Four workers that each read the same keys write a run of all of them each. With the runs
/// held in memory, a build that then goes on with one thread, whose plan counts the one run
/// of its worker, reads its keys again: the files never take more than that plan counts.
#[test]
fn a_build_that_goes_on_with_fewer_threads_holds_the_runs_of_those_alone() {
    let n = 100_000;
    let keys = (0..4 * n).map(|i| text(format!("key-{}", i % n)));
    let mut told = Told::new(keys.collect(), |_| false);
    told.keys.chunk = usize::try_from(n).unwrap();
    let source = Falling {
        told,
        threads: 4.into(),
        reads: 0.into(),
        all: std::sync::Barrier::new(4),
    };
    let options = of_kind(KeyKind::Bytes);
    let (budget, scratch) = (Budget::unlimited(), CountingScratch::default());
    let built = build_set(&source, &options, &budget, &scratch).unwrap();
    assert_eq!(built.set.len(), n);
    assert_eq!(source.told.told().len(), 1);
    assert_eq!(source.reads.load(Ordering::Relaxed), 8);
    // For the dictionary, once its keys are read.
    let aside = scratch.held.lock().unwrap().last_aside;
    let planned = source.told.first().stored_again(1).in_memory();
    assert!(aside <= planned, "{aside} B set aside, {planned} B planned");
}

/// Integer keys too sparse for their bitmap end in the hashed form, whose passes are
/// sized by the sample of the keys: the bitmap counts that sample before the form is
/// built, so the least its keys name holds for keys chosen against the hash. 100,000
/// below 2^27, none of them in the sample and all in one unit of phase B, build in that
/// least, the source told once.
#[test]
fn sparse_integers_chosen_against_the_hash_build_in_the_least_their_bitmap_names() {
    let n = 100_000;
    let hidden = |v: &u64| {
        let h = hash::KeyHash::of(&v.to_be_bytes(), 0);
        hash::top_bits(h.hi, 3) == 0 && h.lo.trailing_zeros() < 10
    };
    let keys: Vec<In> = ((0..1 << 20).map(|i| i * 80).filter(hidden).take(n))
        .map(In::UInt)
        .collect();
    assert_eq!(keys.len(), n);
    let mut source = Told::new(keys, |_| false);
    source.keys.column = IdColumnType::UInt { bits: 64 };
    let options = BuildOptions::default();
    build_set(&source, &options, &Budget::unlimited(), &MemoryScratch).unwrap();
    let exact = source.first();
    let n = u64::try_from(n).unwrap();
    assert_eq!(source.told(), [(n, true)]);
    source.told.lock().unwrap().clear();
    let (_, working) = exact.needs(Rounding::NONE);
    let budget = Budget::new(working.collecting.max(working.building));
    let built = build_set(&source, &options, &budget, &MemoryScratch).unwrap();
    assert_eq!(u64::from(built.set.len()), n);
    assert_eq!(source.told(), [(n, true)]);
}

/// A source that holds `bytes` of `budget` while its chunks are read, as a text input
/// holds its blocks.
struct Blocks<'b> {
    told: Told,
    budget: &'b Budget,
    bytes: u64,
}

impl KeySource for Blocks<'_> {
    fn column(&self) -> IdColumnType {
        self.told.column()
    }

    fn chunks(&self) -> usize {
        self.told.chunks()
    }

    fn begin(&self) -> Result<(), DictionaryError> {
        Ok(self
            .budget
            .try_reserve("blocks", MemoryKind::Anonymous, self.bytes)?)
    }

    fn end(&self) {
        self.budget
            .release("blocks", MemoryKind::Anonymous, self.bytes);
    }

    fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
        self.told.collected(keys)
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        self.told.read_chunk(chunk, f)
    }
}

/// A bitmap of integer keys that the budget does not hold beside the blocks read is not
/// refused with the bitmap's own words: the keys are read again and counted as those of
/// a hashed form are, and the source is told once what they take in a bitmap, at the
/// most; its refusal ends the build. 60,000 keys 65,536 apart, 300,000 that are 4, 48
/// and 100 apart (the dense rule keeps the first and the third bitmap), and 300,000 of
/// which half are 4 apart and half 2,000, each read twice, in a budget that leaves the
/// room of one worker beside the blocks. The count
/// spills the keys of its sample alone, in one run: it writes no other key. What the
/// source is told bounds what the bitmap tells in a budget that holds it, piece by
/// piece; in the least each names, the dictionary is built, the source told the bitmap's
/// count. A source that accepts what it is told is refused in the bitmap's name, with
/// the most it takes; with room for the tables of a set that counts, what the bitmap
/// holds, exactly. With one key the bitmap cannot hold among them, the hashed form is
/// built in the first budget, from one more read.
#[test]
fn a_bitmap_the_budget_does_not_hold_is_planned_from_a_count_of_its_keys() {
    let options = BuildOptions::default();
    for step in [65_536_u64, 4, 48, 100, 0] {
        let n = if step == 65_536 { 60_000 } else { 300_000 };
        // `step` apart; or half of them 4 apart, in bitmaps, then half 2,000 apart, in
        // tables.
        let key = |i: u64| match step {
            0 => 4 * i.min(n / 2) + 2_000 * i.saturating_sub(n / 2),
            step => i * step,
        };
        let spread = |i: u64| key(i.wrapping_mul(2_654_435_761) % n);
        let keys: Vec<u64> = (0..n).map(key).chain((0..n).map(spread)).collect();
        let held = set::bitmap_tried(&(0..n).map(key).collect::<Vec<_>>());
        let passes = hashed_least(&KeyLengths::uniform(n, 8));
        let build = |keys: &[u64], room: u64, beside: u64, refuse| {
            let budget = Budget::new(room);
            let mut told = Told::new(keys.iter().copied().map(In::UInt).collect(), refuse);
            told.keys.column = IdColumnType::UInt { bits: 64 };
            let source = Blocks {
                told,
                budget: &budget,
                bytes: room - beside,
            };
            let scratch = CountingScratch::default();
            let built = build_set(&source, &options, &budget, &scratch);
            let built = built.map(|b| u64::from(b.set.len()));
            assert_eq!(budget.used(), 0, "all given back, built or refused");
            (
                built,
                source.told.told(),
                source.told.told.into_inner().unwrap(),
                [
                    scratch.bytes("id dictionary run"),
                    scratch.bytes("id dictionary sample"),
                ],
            )
        };
        // The passes of the hashed form fit; the bitmap does not fit beside the blocks.
        let small = passes.building.max(2 * passes.collecting);
        let (failed, told, bound, [run, sample]) = build(&keys, small, passes.collecting, |_| true);
        assert!(
            matches!(&failed, Err(DictionaryError::Budget(e)) if e.purpose == "told"),
            "{step}: {failed:?}"
        );
        // One run of the sampled keys alone: its records, those of its sample, and its
        // index.
        assert_eq!(run, sample + (hash::FINE + 2) * 8, "{step}");
        assert!(sample > 0, "{step}");
        assert!(
            matches!(told[..], [(keys, true)] if (n..=n + n * 15 / 100).contains(&keys)),
            "{step}: {told:?}"
        );
        let (built, told, exact, _) = build(&keys, 1 << 30, 1 << 29, |_| false);
        assert_eq!((built.ok(), told.len()), (Some(n), 1));
        let ((resident, working), (at_most, bounds)) = (
            exact[0].needs(Rounding::NONE),
            bound[0].needs(Rounding::NONE),
        );
        assert_eq!(
            working.collecting,
            held.filled + passes.collecting - build::SKETCH_BYTES
        );
        assert!(resident <= at_most, "{step}: {resident} > {at_most}");
        assert!(working.collecting <= bounds.collecting, "{step}");
        assert!(working.building <= bounds.building, "{step}");
        // In the least the bound names, and in the least the bitmap itself does: the
        // room of one worker beside it, on any threads.
        for needs in [bounds, working] {
            let least = needs.building.max(2 * needs.collecting);
            let (built, told, ..) = build(&keys, least, needs.collecting, |_| false);
            let once = [(n, exact[0].likely())];
            assert_eq!((built.ok(), &told[..]), (Some(n), &once[..]), "{step}");
        }
        let (failed, ..) = build(&keys, small, passes.collecting, |_| false);
        assert!(
            matches!(&failed, Err(DictionaryError::Budget(e))
                if e.purpose == "id dictionary dense bitmap" && e.needed >= held.filled),
            "{step}: {failed:?}"
        );
        // With room beside the worker for a table a range, which the bitmaps of these
        // keys do not fit in, the count tells what their set holds, not what it may
        // hold at the most: the least the bitmap itself names while the keys are read,
        // and its bytes in the bitmap's refusal.
        let mut ranges: Vec<u64> = (0..n).map(|i| key(i) >> 16 << 16).collect();
        ranges.dedup();
        let tables = set::bitmap_tried(&ranges);
        if tables.filled < held.filled {
            let beside = passes.collecting + tables.filled;
            let (failed, told, counted, _) = build(&keys, small + tables.filled, beside, |_| true);
            assert!(failed.is_err() && told.len() == 1, "{step}: {failed:?}");
            assert_eq!(
                counted[0].needs(Rounding::NONE).1.collecting,
                working.collecting,
                "{step}"
            );
            // The bound is the set's own where every range is a bitmap, and many times
            // it where most are tables.
            let over = bounds.collecting - working.collecting;
            assert!(
                if step == 0 {
                    over > 10 * held.filled
                } else {
                    over == 0
                },
                "{step}: {over}"
            );
            let (failed, ..) = build(&keys, small + tables.filled, beside, |_| false);
            assert!(
                matches!(&failed, Err(DictionaryError::Budget(e))
                    if e.purpose == "id dictionary dense bitmap" && e.needed == held.filled),
                "{step}: {failed:?}"
            );
        }
        let mut ends = keys;
        ends.push(1 << 32);
        let (built, ..) = build(&ends, small, passes.collecting, |_| false);
        assert_eq!(built.ok(), Some(n + 1), "{step}");
    }
}

/// [`Blocks`] whose first 54 chunks are read at once, each by a worker of its own.
struct Together<'a> {
    blocks: Blocks<'a>,
    reads: std::sync::atomic::AtomicUsize,
    all: std::sync::Barrier,
}

impl KeySource for Together<'_> {
    fn column(&self) -> IdColumnType {
        self.blocks.column()
    }

    fn chunks(&self) -> usize {
        self.blocks.chunks()
    }

    fn begin(&self) -> Result<(), DictionaryError> {
        self.blocks.begin()
    }

    fn end(&self) {
        self.blocks.end();
    }

    fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
        self.blocks.collected(keys)
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        if self
            .reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            < 54
        {
            self.all.wait();
        }
        self.blocks.read_chunk(chunk, f)
    }
}

/// A bitmap builds in the least its model names on more threads than workers the first
/// base holds: 64 threads, 54 of which read a chunk at once, 300,000 keys from 0 read
/// twice, the blocks beside in the budget. A worker beyond the 53 takes 6 KiB of the
/// budget while the bitmap is small, and gives them back when it lacks room for a
/// block.
#[test]
fn the_workers_of_a_bitmap_beyond_its_base_give_their_room_back() {
    let n = 300_000_u64;
    let keys: Vec<u64> = (0..2 * n).map(|i| i % n).collect();
    let held = set::bitmap_tried(&(0..n).collect::<Vec<_>>());
    let least = build::bitmap_least(held, u32::try_from(n - 1).unwrap());
    let room = least.building.max(2 * least.collecting);
    let threads = std::num::NonZeroUsize::new(64).unwrap();
    let (built, told) = everygraph_core::par::with_threads(threads, || {
        let budget = Budget::new(room);
        let mut told = Told::new(keys.iter().copied().map(In::UInt).collect(), |_| false);
        told.keys.column = IdColumnType::UInt { bits: 64 };
        told.keys.chunk = 64;
        let source = Together {
            blocks: Blocks {
                told,
                budget: &budget,
                bytes: room - least.collecting,
            },
            reads: std::sync::atomic::AtomicUsize::new(0),
            all: std::sync::Barrier::new(54),
        };
        // The kind is given: no chunk is read alone to find it.
        let options = of_kind(KeyKind::Integers);
        let built = build_set(&source, &options, &budget, &MemoryScratch);
        let built = built.map(|b| u64::from(b.set.len()));
        (built, source.blocks.told.told())
    })
    .unwrap();
    assert_eq!((built.ok(), &told[..]), (Some(n), &[(n, false)][..]));
}

/// A budget that counts what is reserved for the workers of a collector, against what
/// the workers that live keep at the least: the first one's base, and 6 KiB for each
/// beyond the 53 it holds.
struct Watched<'b> {
    budget: &'b Budget,
    reserved: AtomicU64,
    /// The workers of the threads that have not given theirs up.
    live: AtomicU64,
    /// Blocks of the bitmap refused.
    refused: AtomicU64,
    /// Whether the workers held less than they keep.
    short: AtomicBool,
    /// Whether the threads may give their workers up: once a block is refused and room
    /// is given for it.
    go: (Mutex<bool>, std::sync::Condvar),
}

impl MemoryAccountant for Watched<'_> {
    fn try_reserve(
        &self,
        purpose: &'static str,
        kind: MemoryKind,
        bytes: u64,
    ) -> Result<(), InsufficientBudget> {
        let reserved = self.budget.try_reserve(purpose, kind, bytes);
        match (&reserved, purpose) {
            (Ok(()), "id dictionary distinct keys") => {
                self.reserved.fetch_add(bytes, Ordering::SeqCst);
            }
            (Err(_), dense::PURPOSE) => {
                self.refused.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
        reserved
    }

    fn release(&self, purpose: &'static str, kind: MemoryKind, bytes: u64) {
        self.budget.release(purpose, kind, bytes);
        if purpose != "id dictionary distinct keys" || bytes == 0 {
            return;
        }
        let reserved = self.reserved.fetch_sub(bytes, Ordering::SeqCst) - bytes;
        let beyond = self
            .live
            .load(Ordering::SeqCst)
            .saturating_sub(build::BITMAP_WORKERS);
        if reserved < build::WORKER_BASE + beyond * build::BITMAP_WORKER {
            self.short.store(true, Ordering::SeqCst);
        }
        if self.refused.load(Ordering::SeqCst) > 0 {
            *self.go.0.lock().unwrap() = true;
            self.go.1.notify_all();
        }
    }

    fn available(&self) -> u64 {
        self.budget.available()
    }

    fn pages(&self) -> everygraph_core::Pages {
        self.budget.pages()
    }
}

/// A worker of a bitmap beyond those the first base holds keeps its 6 KiB of the budget
/// until it ends, also once the bitmap asked for the room: 60 threads hold a worker
/// each, seven of them beyond the base, when one more adds a key whose block the budget
/// holds only with their room. That one gives its own room at once, and the block waits
/// for the seven, which end as their threads return them: the key is set, after one
/// refusal, and at no time is less reserved than the workers that live keep.
#[test]
fn a_worker_beyond_the_base_keeps_its_room_until_it_ends() {
    let threads = 60;
    let budget = Budget::new(64 << 20);
    let watched = Watched {
        budget: &budget,
        reserved: AtomicU64::new(0),
        live: AtomicU64::new(threads),
        refused: AtomicU64::new(0),
        short: AtomicBool::new(false),
        go: (Mutex::new(false), std::sync::Condvar::new()),
    };
    let column = IdColumnType::UInt { bits: 64 };
    let options = of_kind(KeyKind::Integers);
    let collector = Collector::new(
        column,
        KeyKind::Integers,
        &options,
        &watched,
        &MemoryScratch,
    )
    .unwrap();
    let taken = std::sync::Barrier::new(usize::try_from(threads).unwrap() + 1);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let worker = collector.worker().unwrap();
                taken.wait();
                let (go, may) = &watched.go;
                drop(may.wait_while(go.lock().unwrap(), |go| !*go).unwrap());
                watched.live.fetch_sub(1, Ordering::SeqCst);
                drop(worker);
            });
        }
        taken.wait();
        let mut worker = collector.worker().unwrap();
        // No room for the first block of the bitmap, but with what the workers keep.
        let rest = budget.available() - 1024;
        let _rest = scratch::Reservation::new(&watched, "the blocks read", rest).unwrap();
        worker.add(0, Key::UInt(7)).unwrap();
    });
    assert_eq!(watched.refused.load(Ordering::SeqCst), 1);
    assert!(!watched.short.load(Ordering::SeqCst));
    let distinct = collector.finish().unwrap();
    assert_eq!(distinct.collected().keys(), 1);
}

/// A bitmap that asks the workers beyond the base for their room does not wait for the
/// workers its own thread holds, as with a parallel call nested in `read_chunk`: one
/// thread holds the workers the first base holds and two beyond it, and one more adds a
/// key whose block the budget holds only with the room they keep. It gives its own room
/// and waits for no other, and the block is refused again, the two rooms still held.
#[test]
fn a_thread_that_holds_workers_beyond_the_base_does_not_wait_for_their_room() {
    let budget = Budget::new(64 << 20);
    let options = of_kind(KeyKind::Integers);
    let column = IdColumnType::UInt { bits: 64 };
    let collector =
        Collector::new(column, KeyKind::Integers, &options, &budget, &MemoryScratch).unwrap();
    let held: Vec<_> = (0..build::BITMAP_WORKERS + 2)
        .map(|_| collector.worker().unwrap())
        .collect();
    let mut last = collector.worker().unwrap();
    let rest = budget.available() - 1024;
    let _rest = scratch::Reservation::new(&budget, "the blocks read", rest).unwrap();
    let kept = budget.used();
    let refused = last.add(0, Key::UInt(7));
    assert!(
        matches!(&refused, Err(DictionaryError::Budget(_))),
        "{refused:?}"
    );
    assert_eq!(
        budget.used(),
        kept - build::BITMAP_WORKER,
        "the last one's room given"
    );
    drop((last, held));
}

/// Two threads that each hold a worker beyond the base and ask the bitmap for room from
/// a nested one do not wait for each other: the rooms held by the threads that wait are
/// not waited for, and the wait ends for both at once, also where the first out keeps
/// its workers until the other has returned (`Pool::waits_ended`: else the other, woken
/// after the first left, waits for the first's room). Each block is then asked for
/// again. 20 rounds, so that the other thread checks the wait again after the first
/// left in some of them. The threads are not scoped, so that a wait that never ends fails
/// the test at its deadline (120 s, far above the milliseconds it takes) instead of
/// hanging it.
#[test]
fn two_threads_that_hold_workers_beyond_the_base_do_not_wait_for_each_other() {
    for _ in 0..20 {
        let budget: &'static Budget = Box::leak(Box::new(Budget::new(64 << 20)));
        let options = Box::leak(Box::new(of_kind(KeyKind::Integers)));
        let column = IdColumnType::UInt { bits: 64 };
        let collector: &'static Collector<'static, MemoryScratch> = Box::leak(Box::new(
            Collector::new(column, KeyKind::Integers, options, budget, &MemoryScratch).unwrap(),
        ));
        let base: Vec<_> = (0..build::BITMAP_WORKERS)
            .map(|_| collector.worker().unwrap())
            .collect();
        let taken: &'static std::sync::Barrier = Box::leak(Box::new(std::sync::Barrier::new(3)));
        let (done, ended) = std::sync::mpsc::channel();
        for key in [7_u64, 1 << 20] {
            let done = done.clone();
            std::thread::spawn(move || {
                let outer = collector.worker().unwrap();
                let mut nested = collector.worker().unwrap();
                taken.wait();
                taken.wait();
                let added = nested.add(0, Key::UInt(key)).map(|_| ());
                done.send(added).unwrap();
                // Kept until both threads have returned from the wait.
                taken.wait();
                drop((nested, outer));
            });
        }
        taken.wait();
        let rest = budget.available() - 1024;
        let rest = scratch::Reservation::new(budget, "the blocks read", rest).unwrap();
        taken.wait();
        for _ in 0..2 {
            let added = ended
                .recv_timeout(std::time::Duration::from_secs(120))
                .expect("a thread that waits for the other's room");
            assert!(
                matches!(&added, Ok(()) | Err(DictionaryError::Budget(_))),
                "{added:?}"
            );
        }
        taken.wait();
        drop((rest, base));
    }
}

/// A budget that does not hold the sample of the keys collected is refused with the
/// figures of the keys read: as their hashes likely place them, then, where that plan
/// fits, wherever they fall. 20,000 keys in the budget of one worker.
#[test]
fn a_build_whose_sample_does_not_fit_is_told_the_keys_read() {
    let keys: Vec<In> = (0..20_000).map(|i| text(format!("k{i}"))).collect();
    let options = of_kind(KeyKind::Bytes);
    let budget = Budget::new(hashed_least(&lengths_of(&keys)).collecting);
    let source = Told::new(keys, |c| !c.likely());
    let failed = build_set(&source, &options, &budget, &MemoryScratch);
    assert!(
        matches!(&failed, Err(DictionaryError::Budget(e)) if e.purpose == "told"),
        "{failed:?}"
    );
    assert_eq!(source.told(), [(20_000, true), (20_000, false)]);
}

/// Blocks of their sizes, or of whole pages of 64 KiB from 128 KiB on, the largest of a system
/// that Everygraph runs on.
fn pages() -> impl Strategy<Value = Pages> {
    let large = Pages::HEAP.with_rounding(|| Rounding {
        from: 128 << 10,
        page: 64 << 10,
    });
    prop_oneof![Just(Pages::HEAP), Just(large)]
}

proptest! {
    // The same cases in every run, after those of `proptest-regressions`.
    #![proptest_config(ProptestConfig {
        rng_seed: proptest::test_runner::RngSeed::Fixed(0),
        ..everygraph_oracle::strategies::config(15)
    })]
    /// A dictionary builds in the least its model names (`build::hashed_least`,
    /// `set::working_for`): text keys of 1 to 15 bytes, the first `long` of them 200
    /// bytes longer, and sparse integers (hashed), up to 200,000 keys;
    /// and integers `step` apart collected in a bitmap, which the dense rule keeps, or
    /// gives up for the hashed form, or which ends at a key of 2^32 or more, or below 0; the source
    /// holds no block in the budget. Its files hold no more than was set aside for them.
    /// The blocks of the passes are of whole pages, or not. The set that was built says what it
    /// needed ([`Set::working`]): no more, as much while its keys were collected in a bitmap, and
    /// it builds in that too.
    #[test]
    fn a_dictionary_builds_in_the_least_its_model_names(
        n in 1_u64..200_000,
        form in 0_u8..5,
        width in 1_usize..16,
        long in 0_u64..2_000,
        step in prop_oneof![Just(1_u64), 2_u64..200, 1_000_u64..100_000],
        pages in pages(),
    ) {
        let rounding = pages.rounding();
        let hashed_least = |lengths: &KeyLengths| {
            build::hashed_least(lengths, build::Sampled::Unknown, false, rounding)
        };
        let spread = |i: u64| i.wrapping_mul(2_654_435_761) % n;
        let name = |i: u64| {
            let pad = if spread(i) < long { 200 } else { 0 };
            text(format!("{:0>w$}", spread(i), w = width + pad))
        };
        // Of form 4, a third are below 0.
        let below = if form == 4 { n / 3 } else { 0 };
        let apart = |i: u64| (i.cast_signed() - below.cast_signed()) * step.cast_signed();
        let (column, keys): (IdColumnType, Vec<In>) = match form {
            0 => (IdColumnType::Utf8, (0..2 * n).map(name).collect()),
            1 => (IdColumnType::UInt { bits: 64 }, (0..2 * n).map(|i| In::UInt(spread(i) * 1_000_003)).collect()),
            4 => (IdColumnType::Int { bits: 64 }, (0..2 * n).map(|i| In::Int(apart(spread(i)))).collect()),
            _ => (IdColumnType::UInt { bits: 64 }, (0..2 * n).map(|i| In::UInt(spread(i) * step)).collect()),
        };
        // Text of digits may be detected as integers, of 8 bytes once normalized.
        let least = match form {
            0 => {
                let text = hashed_least(&lengths_of(&keys));
                let integers = hashed_least(&KeyLengths::uniform(n, 8));
                Working {
                    collecting: text.collecting,
                    building: text.building.max(integers.building),
                }
            }
            1 => hashed_least(&KeyLengths::uniform(n, 8)),
            _ => {
                let held = (0..n).filter_map(|i| u64::try_from(apart(i)).ok());
                let held: Vec<u64> = held.filter(|&k| k < 1 << 32).collect();
                let largest = held.last().copied().filter(|_| widen(held.len()) == n);
                let tried = set::bitmap_tried(&held);
                set::working_for(n, hashed_least(&KeyLengths::uniform(n, 8)), (largest, tried), true)
            }
        };
        let source = Listed { column, keys, chunk: 4096 };
        let budget = Budget::new(least.collecting.max(least.building)).with_pages(pages);
        let options = BuildOptions {
            max_keys: (form < 2).then_some(2 * n),
            dense: form >= 2,
            ..BuildOptions::default()
        };
        let scratch = CountingScratch::default();
        let built = build_set(&source, &options, &budget, &scratch);
        prop_assert!(built.is_ok(), "{:?} in {:?}: {:?}", n, least, built.err());
        if form >= 2 {
            let said = built.unwrap().set.working(rounding).unwrap();
            prop_assert_eq!(said.collecting, least.collecting);
            prop_assert!(said.building <= least.building, "{:?} of {:?}", said, least);
            let budget = Budget::new(said.collecting.max(said.building)).with_pages(pages);
            let built = build_set(&source, &options, &budget, &scratch);
            prop_assert!(built.is_ok(), "{:?} in {:?}: {:?}", n, said, built.err());
        }
    }

    /// A dictionary builds in the least named once its keys are collected
    /// ([`Collected::needs`]: the sketch's figures, the sample taken), and in any room
    /// above it, the source told once: text keys of 1 to 15 bytes, each read twice, up
    /// to 200,000 of them, `long` of them up to 3,000 bytes longer, first in the order
    /// or spread over it.
    #[test]
    fn a_dictionary_builds_in_the_least_named_once_its_keys_are_collected(
        n in 1_u64..200_000,
        width in 1_usize..16,
        (long, pad, first) in (0_u64..2_000, 1_usize..3_000, any::<bool>()),
        above in 0_u64..(64 << 20),
        pages in pages(),
    ) {
        let spread = |i: u64| i.wrapping_mul(2_654_435_761) % n;
        let name = |i: u64| {
            let key = if first { i % n } else { spread(i) };
            let pad = if key < long { pad } else { 0 };
            text(format!("{:0>w$}", key, w = width + pad))
        };
        let options = of_kind(KeyKind::Bytes);
        let source = Told::new((0..2 * n).map(name).collect(), |_| false);
        build_set(&source, &options, &Budget::unlimited(), &MemoryScratch).unwrap();
        let collected = source.first();
        let building = collected.needs(pages.rounding()).1.building;
        let least = building.max(hashed_least(&KeyLengths::default()).collecting);
        for room in [least, least + above] {
            source.told.lock().unwrap().clear();
            let budget = Budget::new(room).with_pages(pages);
            let scratch = CountingScratch::default();
            let built = build_set(&source, &options, &budget, &scratch);
            prop_assert!(built.is_ok(), "{} keys in {}: {:?}", n, room, built.err());
            prop_assert_eq!(source.told().len(), 1);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        rng_seed: proptest::test_runner::RngSeed::Fixed(0),
        ..everygraph_oracle::strategies::config(16)
    })]
    /// Long keys and a sparse sample: up to 30,000 text keys, `long` of them of up to
    /// `most` bytes (up to the longest key allowed), first in the order or spread over
    /// it, the others of 1 to 12 bytes. Few keys leave the sample empty or with one key,
    /// long or short, so that its average key says little of the others. The dictionary
    /// builds in the least its model names before the read, in the least named once the
    /// keys are collected, and in a room above each.
    #[test]
    fn long_keys_with_a_sparse_sample_build_in_the_least_named(
        n in prop_oneof![1_u64..700, 700_u64..30_000],
        (long, most, even, first) in (0_u64..1_200, 1_usize..=MAX_KEY_BYTES, any::<bool>(), any::<bool>()),
        above in 0_u64..(64 << 20),
        pages in pages(),
    ) {
        let spread = |i: u64| i.wrapping_mul(2_654_435_761) % n;
        let name = |i: u64| {
            let key = if first { i % n } else { spread(i) };
            let mut bytes = format!("{key}").into_bytes();
            if key < long {
                let len = if even { most } else { 1 + usize::try_from(splitmix(key)).unwrap_or(0) % most };
                bytes.resize(len.max(bytes.len()), b'.');
            }
            In::Bytes(bytes)
        };
        let options = of_kind(KeyKind::Bytes);
        let source = Told::new((0..n + n / 2).map(name).collect(), |_| false);
        let lengths = lengths_of(&source.keys.keys);
        let unknown = build::Sampled::Unknown;
        let before = build::hashed_least(&lengths, unknown, false, pages.rounding());
        let mut rooms = vec![before.collecting.max(before.building)];
        for i in 0..4 {
            if i == 1 {
                let collecting = before.collecting;
                rooms.push(source.first().needs(pages.rounding()).1.building.max(collecting));
            }
            let room = rooms[i / 2] + (i as u64 % 2) * above;
            source.told.lock().unwrap().clear();
            let budget = Budget::new(room).with_pages(pages);
            let built = build_set(&source, &options, &budget, &MemoryScratch);
            prop_assert!(built.is_ok(), "{} keys in {} ({:?}): {:?}", n, room, rooms, built.err());
            prop_assert_eq!(source.told().len(), 1);
        }
    }
}

/// With scratch held in memory, a dictionary of text keys builds at what is planned for it
/// before the read (`Stored::ahead`, beside the least of its passes) and at budgets above
/// it, by small steps and large: whichever worker reads which chunk, its tables leave room
/// for the runs they spill. Keys read once, keys read many times and keys drawn at random,
/// on 1 to 8 threads.
#[cfg(feature = "native")]
#[test]
fn a_dictionary_in_scratch_held_in_memory_builds_in_what_is_planned() {
    use crate::native::metered::Metered;
    use everygraph_core::{Memory, par};

    let drawn = |i: u64| splitmix(i) % 60_000;
    let keys: [(&str, Vec<u64>); 3] = [
        // They fill a table of 2^18 keys: it and their run together are more than the
        // budgets planned.
        ("once", (0..1 << 18).collect()),
        (
            "in turn",
            (0..360_000).map(|i| i * 7_919 % 30_000).collect(),
        ),
        ("at random", (0..240_000).map(drawn).collect()),
    ];
    for (name, keys) in keys {
        let read: Vec<In> = keys.iter().map(|k| text(format!("{k:012}"))).collect();
        let distinct = keys.iter().collect::<std::collections::BTreeSet<_>>().len();
        let lengths = lengths_of(&read);
        let least = build::hashed_least(&lengths, build::Sampled::Unknown, false, Rounding::NONE);
        let reads = widen(read.len());
        let source = Listed {
            column: IdColumnType::Utf8,
            keys: read,
            chunk: 1000,
        };
        let options = of_kind(KeyKind::Bytes);
        for threads in [1, 2, 4, 8] {
            let files = Stored::ahead(&lengths, None, (reads, threads));
            let planned = files.in_memory() + least.collecting.max(least.building);
            for percent in [100, 101, 102, 105, 125] {
                let budget = planned * percent / 100;
                let ledger = Arc::new(Budget::new(budget));
                let memory = Memory::from(Arc::clone(&ledger));
                let scratch = Metered::new(&MemoryScratch, Some(&memory));
                let on = std::num::NonZeroUsize::new(usize::try_from(threads).unwrap()).unwrap();
                let built = par::with_threads(on, || {
                    build_set(&source, &options, &*ledger, &scratch)
                        .map(|built| u64::from(built.set.len()))
                });
                let built = built.unwrap();
                assert!(
                    matches!(built, Ok(n) if n == widen(distinct)),
                    "{name}: on {threads} threads in {budget} of {planned}: {built:?}"
                );
            }
        }
    }
}

/// A worker that has spilled its smallest table while another holds the rest of the budget
/// ends, and its thread goes on with the worker of the other: with scratch held in memory,
/// no run needs room that another worker took. The budget has 8 KiB left, less than the
/// smallest run, and the other worker comes back only once this one has asked for room, or
/// just before. Without another worker to wait for, the refusal is that of the room.
#[cfg(feature = "native")]
#[test]
fn a_worker_without_room_for_its_next_run_goes_on_with_one_returned() {
    use crate::native::metered::Metered;
    use everygraph_core::Memory;
    use std::sync::mpsc::channel;

    let key = |i: u64| format!("{i:012}");
    let smallest = 1_u64 << 10;
    for alone in [false, true] {
        let budget = Arc::new(Budget::new(64 << 20));
        let memory = Memory::from(Arc::clone(&budget));
        let scratch = Metered::new(&MemoryScratch, Some(&memory));
        let options = of_kind(KeyKind::Bytes);
        let mut collector = Collector::new(
            IdColumnType::Utf8,
            KeyKind::Bytes,
            &options,
            &*budget,
            &scratch,
        )
        .unwrap();
        collector.leave_rooms().unwrap();
        let mut worker = collector.worker().unwrap();
        for i in 0..smallest {
            worker.add(i, Key::Bytes(key(i).as_bytes())).unwrap();
        }
        let ((taken, wait), (asks, asked)) = (channel(), channel::<()>());
        let added = std::thread::scope(|threads| {
            if !alone {
                let (collector, key) = (&collector, &key);
                threads.spawn(move || {
                    let mut other = collector.worker().unwrap();
                    for i in smallest..40_000 {
                        other.add(i, Key::Bytes(key(i).as_bytes())).unwrap();
                    }
                    taken.send(()).unwrap();
                    asked.recv().unwrap();
                    drop(other);
                });
                wait.recv().unwrap();
            }
            let rest = budget.available() - (8 << 10);
            let rest = scratch::Reservation::new(&*budget, "the blocks read", rest).unwrap();
            asks.send(()).unwrap();
            let added = (40_000..42_000)
                .try_for_each(|i| worker.add(i, Key::Bytes(key(i).as_bytes())).map(|_| ()));
            drop((worker, rest));
            added
        });
        if alone {
            assert!(
                matches!(&added, Err(DictionaryError::Budget(_))),
                "{added:?}"
            );
            continue;
        }
        added.unwrap();
        let built = collector.finish().unwrap().build(&|_| ()).unwrap();
        assert_eq!(built.len(), 42_000);
    }
}
