// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Results kept in the graph file (`docs/spec/eg-container.md` § 6, "Results"): the
//! graph identity as the graph's record gives it, and a result served only under its
//! own key and graph, and while the columns and results it read are unchanged. The crash
//! guarantees of storing one are tested with the container's (`tests/all/container.rs`).
//!
//! Not run under Miri, like `tests/all/container.rs`: safe code, and hashing makes it take
//! minutes there.

#![forbid(unsafe_code)]
#![cfg(not(miri))]

use everygraph_core::{MemorySource, ReadError};
use everygraph_format::container::{
    ColumnDigest, Container, ContainerError, GraphIdentity, Input, Kind, Provenance, ResultKey,
    SECTION_INPUT, Value, ValueType, Writer,
};

use crate::support::bytes;

type Mem = MemorySource<Vec<u8>>;

fn about() -> Provenance {
    Provenance {
        engine: "everygraph test".into(),
        started: Some(5),
        finished: Some(6),
        ..Provenance::default()
    }
}

/// The graph identity the graph record of [`graph`] gives.
const ID: [u8; 32] = [0x5A; 32];
/// Two property columns of [`graph`].
const AGE: &str = "nodes/arrow/age";
const NAME: &str = "nodes/arrow/name";
/// The sections of [`graph`], its record included.
const GRAPH_SECTIONS: usize = 7;

/// The sections of [`graph`] but its record: name, kind, and the seed and length of
/// their bytes.
const PARTS: [(&str, Kind, u64, usize); 5] = [
    ("adjacency.out.index", Kind::ADJACENCY_INDEX, 0, 300),
    ("adjacency.out.data", Kind::ADJACENCY_DATA, 1, 5000),
    ("ids.keys", Kind::ID_DICTIONARY, 2, 40),
    (AGE, Kind::COLUMN, 3, 100),
    (NAME, Kind::COLUMN, 4, 100),
];

/// The hash of section `name` of [`graph`], as 64 hexadecimal digits.
fn hash_of(name: &str) -> String {
    let (_, _, seed, len) = PARTS.iter().find(|p| p.0 == name).unwrap();
    blake3::hash(&bytes(*seed, *len)).to_hex().to_string()
}

/// A graph record made for the sections of [`graph`] (spec § 6): it gives `graph` as the
/// identity, and digests of `AGE` and `NAME` whose bytes are all `age` and all `name`.
fn ingest(graph: [u8; 32], age: u8, name: u8) -> Provenance {
    let digest =
        |b: u8, column: &str| format!("{} {}", ColumnDigest::from_bytes([b; 32]), hash_of(column));
    let mut sections = blake3::Hasher::new();
    for name in ["adjacency.out.index", "adjacency.out.data"] {
        sections.update(
            blake3::hash(&bytes(
                PARTS.iter().find(|p| p.0 == name).unwrap().2,
                PARTS.iter().find(|p| p.0 == name).unwrap().3,
            ))
            .as_bytes(),
        );
    }
    Provenance {
        operation: "ingest".into(),
        parameters: [
            (
                "graph".to_owned(),
                GraphIdentity::from_bytes(graph).to_string(),
            ),
            (
                "graph.sections".to_owned(),
                sections.finalize().to_hex().to_string(),
            ),
            (ColumnDigest::parameter(AGE), digest(age, AGE)),
            (ColumnDigest::parameter(NAME), digest(name, NAME)),
        ]
        .into_iter()
        .collect(),
        ..about()
    }
}

/// A graph: the two sections of an adjacency, a dictionary section and two columns,
/// with a record that gives identity `ID`; and a section of a private kind. The
/// container does not read the sections: what it serves follows from the record.
fn graph() -> Writer<Mem> {
    let mut w = Writer::create(Mem::default()).unwrap();
    w.add_provenance("provenance/ingest", &ingest(ID, 1, 2))
        .unwrap();
    for (name, kind, seed, len) in PARTS {
        w.add_section(name, kind, &bytes(seed, len), Some("provenance/ingest"))
            .unwrap();
    }
    w.add_section("x.private", Kind::PRIVATE, &bytes(9, 10), None)
        .unwrap();
    w.commit().unwrap();
    w
}

/// The identity of another graph than `graph()`'s.
fn empty_graph() -> GraphIdentity {
    Writer::create(Mem::default())
        .unwrap()
        .graph_identity()
        .unwrap()
}

fn reopen(w: Writer<Mem>) -> Container<Mem> {
    Container::open(w.into_sink()).unwrap()
}

/// The values stored under `key`, or `None`.
fn find<T: Value + Default>(file: &Container<Mem>, key: &ResultKey) -> Option<Vec<T>> {
    let stored = file.find_result(key).unwrap()?;
    let mut out = vec![T::default(); usize::try_from(stored.len()).unwrap()];
    stored.read(0, &mut out).unwrap();
    Some(out)
}

fn pagerank(graph: GraphIdentity, version: u32, deterministic: bool) -> ResultKey {
    ResultKey::new(graph, "pagerank", version, deterministic)
        .unwrap()
        .with("damping", "0.85")
        .unwrap()
        .with("iterations", "20")
        .unwrap()
}

#[test]
fn the_identity_is_the_one_the_graph_record_gives() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    assert_eq!(id, GraphIdentity::from_bytes(ID));
    // Nothing but the record of the out-adjacency changes it: not other records,
    // private sections, columns, dictionary sections or results.
    w.add_provenance("p", &about()).unwrap();
    w.add_section("x.more", Kind::PRIVATE, b"x", Some("p"))
        .unwrap();
    w.add_section("nodes/arrow/more", Kind::COLUMN, b"column", Some("p"))
        .unwrap();
    w.remove("ids.keys").unwrap();
    let key = pagerank(id, 1, true);
    w.add_result(&key, &about(), &[1.0_f64]).unwrap();
    assert_eq!(w.graph_identity().unwrap(), id);
    w.commit().unwrap();
    let file = reopen(w);
    assert_eq!(file.graph_identity().unwrap(), id);
    assert_eq!(
        file.find_result(&key)
            .unwrap()
            .unwrap()
            .provenance()
            .parameters["graph"],
        id.to_string()
    );

    // A file without a graph holds the graph of no node, undirected: spec § 6
    // computed here from its text.
    let mut no_graph = b"EGGRAPH\0".to_vec();
    no_graph.extend_from_slice(&[0; 25]);
    assert_eq!(empty_graph().as_bytes(), blake3::hash(&no_graph).as_bytes());

    // An out-adjacency without a record, or whose record gives no identity or one not
    // written as 64 lowercase hexadecimal digits: the file has none, and no result is
    // found or stored in it.
    let bad = [
        "".to_owned(),
        "5A".repeat(32),
        "5a".repeat(31),
        "5a".repeat(33),
    ];
    for graph in std::iter::once(None).chain(bad.iter().map(Some)) {
        let mut w = Writer::create(Mem::default()).unwrap();
        let mut record = ingest(ID, 1, 2);
        record.parameters.remove("graph");
        if let Some(g) = graph {
            record.parameters.insert("graph".into(), g.clone());
        }
        w.add_provenance("provenance/ingest", &record).unwrap();
        let refer = graph.map(|_| "provenance/ingest");
        w.add_section("adjacency.out.index", Kind::ADJACENCY_INDEX, b"i", refer)
            .unwrap();
        let no_identity =
            |r: Result<_, ContainerError>| matches!(r, Err(ContainerError::NoIdentity));
        assert!(no_identity(w.graph_identity().map(drop)), "{graph:?}");
        assert!(no_identity(
            w.add_result(&key, &about(), &[1_u32]).map(drop)
        ));
        w.commit().unwrap();
        let file = reopen(w);
        assert!(no_identity(file.graph_identity().map(drop)));
        assert!(no_identity(file.find_result(&key).map(drop)));
        assert!(file.results().unwrap().is_empty());
    }
}

#[test]
fn a_result_is_served_only_under_its_own_key_and_graph() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    let ranks = [0.25_f64, 0.5, 0.125, 0.125];
    let fast = [0.3_f64, 0.4, 0.2, 0.1];
    w.add_result(&pagerank(id, 1, true), &about(), &ranks)
        .unwrap();
    w.add_result(&pagerank(id, 1, false), &about(), &fast)
        .unwrap();
    w.commit().unwrap();
    let file = reopen(w);

    assert_eq!(
        find::<f64>(&file, &pagerank(id, 1, true)),
        Some(ranks.to_vec())
    );
    // A `fast` result is never served for a deterministic request, nor the reverse.
    assert_eq!(
        find::<f64>(&file, &pagerank(id, 1, false)),
        Some(fast.to_vec())
    );
    // Any other key misses: a new version of the algorithm, another parameter value,
    // one parameter more or less, another operation, another graph.
    let misses = [
        pagerank(id, 2, true),
        ResultKey::new(id, "pagerank", 1, true)
            .unwrap()
            .with("damping", "0.9")
            .unwrap()
            .with("iterations", "20")
            .unwrap(),
        pagerank(id, 1, true).with("seed", "1").unwrap(),
        ResultKey::new(id, "pagerank", 1, true)
            .unwrap()
            .with("damping", "0.85")
            .unwrap(),
        ResultKey::new(id, "katz", 1, true)
            .unwrap()
            .with("damping", "0.85")
            .unwrap()
            .with("iterations", "20")
            .unwrap(),
        pagerank(empty_graph(), 1, true),
    ];
    for key in &misses {
        assert!(file.find_result(key).unwrap().is_none(), "{key:?}");
    }
    let stored = file.find_result(&pagerank(id, 1, true)).unwrap().unwrap();
    assert_eq!(stored.value_type(), ValueType::F64);
    assert_eq!((stored.len(), stored.is_empty()), (4, false));
    assert_eq!(file.get(stored.name()).unwrap().kind, Kind::RESULT);
    assert_eq!(stored.provenance().engine, "everygraph test");
    assert_eq!(stored.provenance().operation, "pagerank");
    assert_eq!(stored.provenance().finished, Some(6));
    let listed = file.results().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|r| r.of_this_graph && r.bytes > 0));
    assert!(listed.windows(2).all(|w| w[0].name < w[1].name));
    let ops: Vec<&str> = listed.iter().map(|r| &*r.provenance.operation).collect();
    assert_eq!(ops, ["pagerank", "pagerank"]);

    // After the graph changes, the stored result is not served for the new graph,
    // and the old key no longer matches the file.
    let mut w = Writer::update(file.source().clone()).unwrap();
    w.add_provenance("provenance/rebuilt", &ingest([0xA5; 32], 1, 2))
        .unwrap();
    w.set_provenance("adjacency.out.index", Some("provenance/rebuilt"))
        .unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    let new_id = file.graph_identity().unwrap();
    assert_ne!(new_id, id);
    assert!(file.find_result(&pagerank(id, 1, true)).unwrap().is_none());
    assert!(
        file.find_result(&pagerank(new_id, 1, true))
            .unwrap()
            .is_none()
    );
    // The old result is still in the file, as a result of the earlier graph.
    assert_eq!(
        file.entries()
            .iter()
            .filter(|e| e.kind == Kind::RESULT)
            .count(),
        2
    );
    let listed = file.results().unwrap();
    assert!(listed.len() == 2 && listed.iter().all(|r| !r.of_this_graph));
}

/// The input that names section `e` of the file.
fn section_input(e: &everygraph_format::container::Entry) -> Input {
    Input {
        name: e.name.to_string(),
        bytes: e.len,
        modified: None,
        algorithm: SECTION_INPUT.into(),
        digest: e.hash.to_vec(),
    }
}

/// A result written through the container's public calls, by another writer, need not
/// list the inputs of the results it read: the reader finds a change below anyway; and
/// a section of the file it read that is gone makes it stale. Only the records of
/// results are followed (spec § 6, "Lineage").
#[test]
fn the_reader_checks_the_inputs_of_the_results_a_result_read() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    let age = w.column_digest(AGE).unwrap().unwrap();
    let a = ResultKey::new(id, "a", 1, true).unwrap();
    let reads_age = Provenance {
        inputs: vec![age.input(AGE)],
        ..about()
    };
    w.add_result(&a, &reads_age, &[1_u32]).unwrap();
    let from = |input: Input, op: &str| {
        let b = ResultKey::new(id, op, 1, true).unwrap();
        let record = Provenance {
            inputs: vec![input],
            ..record_of(&b)
        };
        (b, record)
    };
    // `b` names `a` alone; `c` names the dictionary section `ids.keys`.
    let (b, b_record) = from(
        section_input(w.get(&a.section_name().unwrap()).unwrap()),
        "b",
    );
    let (c, c_record) = from(section_input(w.get("ids.keys").unwrap()), "c");
    // `d` names `notes`, whose record reads `age` but is not a result's: not followed.
    w.add_provenance("notes.provenance", &reads_age).unwrap();
    w.add_section("notes", Kind::PRIVATE, b"notes", Some("notes.provenance"))
        .unwrap();
    let (d, d_record) = from(section_input(w.get("notes").unwrap()), "d");
    for (key, record) in [(&b, &b_record), (&c, &c_record), (&d, &d_record)] {
        let name = key.section_name().unwrap();
        let record_name = format!("{name}.provenance");
        w.add_provenance(&record_name, record).unwrap();
        w.add_section(
            &name,
            Kind::RESULT,
            &result_bytes(1, &7_u32.to_le_bytes()),
            Some(&record_name),
        )
        .unwrap();
    }
    w.commit().unwrap();
    let file = reopen(w);
    assert_eq!(find::<u32>(&file, &b), Some(vec![7]));
    assert_eq!(find::<u32>(&file, &c), Some(vec![7]));
    // `age` changes, and `ids.keys` is removed.
    let mut w = Writer::update(file.source().clone()).unwrap();
    w.add_provenance("provenance/age", &ingest(ID, 9, 2))
        .unwrap();
    w.set_provenance(AGE, Some("provenance/age")).unwrap();
    w.remove("ids.keys").unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    assert!(file.find_result(&a).unwrap().is_none());
    assert!(
        file.find_result(&b).unwrap().is_none(),
        "b read a, which read age"
    );
    assert!(
        file.find_result(&c).unwrap().is_none(),
        "c read a section now gone"
    );
    assert_eq!(
        find::<u32>(&file, &d),
        Some(vec![7]),
        "d read a section whose record is not a result's"
    );
}

#[test]
fn a_result_is_served_only_while_the_inputs_it_names_are_unchanged() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    let age = w.column_digest(AGE).unwrap().unwrap();
    let name = w.column_digest(NAME).unwrap().unwrap();
    assert_eq!(age, ColumnDigest::from_bytes([1; 32]));
    let reads = |columns: &[(&str, ColumnDigest)]| Provenance {
        inputs: columns.iter().map(|&(c, d)| d.input(c)).collect(),
        ..about()
    };
    let key = |op: &str| ResultKey::new(id, op, 1, true).unwrap();
    // An input that is not in the file (the file a build read) is not checked.
    let read_a_file = Provenance {
        inputs: vec![Input {
            name: "edges.csv".into(),
            bytes: 10,
            modified: None,
            algorithm: "blake3".into(),
            digest: vec![7; 32],
        }],
        ..about()
    };
    w.add_result(&key("plain"), &read_a_file, &[1_u32]).unwrap();
    w.add_result(&key("by-age"), &reads(&[(AGE, age)]), &[2_u32])
        .unwrap();
    w.add_result(&key("by-name"), &reads(&[(NAME, name)]), &[3_u32])
        .unwrap();
    // A result computed from another names it by its section hash.
    let plain = w.get(&key("plain").section_name().unwrap()).unwrap();
    let from_plain = Provenance {
        inputs: vec![Input {
            name: plain.name.to_string(),
            bytes: plain.len,
            modified: None,
            algorithm: SECTION_INPUT.into(),
            digest: plain.hash.to_vec(),
        }],
        ..about()
    };
    w.add_result(&key("from-plain"), &from_plain, &[4_u32])
        .unwrap();
    // A result computed from a result that read a column names only that result: the
    // reader checks the inputs of the results it read too (spec § 6, "Lineage").
    let by_age = w.get(&key("by-age").section_name().unwrap()).unwrap();
    let from_age = Provenance {
        inputs: vec![section_input(by_age)],
        ..about()
    };
    w.add_result(&key("from-age"), &from_age, &[6_u32]).unwrap();
    // One that names a part of it, of whatever kind, is checked through it too.
    let mut part = w
        .begin_result_part(&key("by-age"), "q.data", Kind::RESULT_ADJACENCY_DATA)
        .unwrap();
    part.write(&[1, 2, 3]).unwrap();
    part.finish().unwrap();
    let q = format!("{}/q.data", key("by-age").section_name().unwrap());
    let from_part = Provenance {
        inputs: vec![section_input(w.get(&q).unwrap())],
        ..about()
    };
    w.add_result(&key("from-part"), &from_part, &[7_u32])
        .unwrap();
    // A result whose inputs are not those the file holds is refused.
    for wrong in [
        reads(&[(AGE, name)]),
        reads(&[("nodes/arrow/gone", age)]),
        reads(&[("ids.keys", age)]),
    ] {
        assert!(matches!(
            w.add_result(&key("wrong"), &wrong, &[0_u32]),
            Err(ContainerError::InvalidResult(_))
        ));
    }
    w.commit().unwrap();
    let file = reopen(w);
    let ops = [
        "plain",
        "by-age",
        "by-name",
        "from-plain",
        "from-age",
        "from-part",
    ];
    let served = |file: &Container<Mem>| -> Vec<bool> {
        ops.iter()
            .map(|op| file.find_result(&key(op)).unwrap().is_some())
            .collect()
    };
    assert_eq!(served(&file), [true; 6]);

    // Column `age` changes: its record gives a new digest. The graph identity stays,
    // and only the result that read it is stale.
    let mut w = Writer::update(file.source().clone()).unwrap();
    w.add_provenance("provenance/age", &ingest(ID, 9, 2))
        .unwrap();
    w.set_provenance(AGE, Some("provenance/age")).unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    assert_eq!(file.graph_identity().unwrap(), id);
    assert_eq!(served(&file), [true, false, true, true, false, false]);
    let changed = |file: &Container<Mem>, op: &str| -> Vec<String> {
        let name = key(op).section_name().unwrap();
        let listed = file.results().unwrap();
        let r = listed.into_iter().find(|r| r.name == name).unwrap();
        assert!(r.of_this_graph);
        r.changed
    };
    assert_eq!(changed(&file, "by-age"), [AGE]);
    assert!(changed(&file, "by-name").is_empty());

    // `plain` stored again with other values: the result computed from it is stale.
    // Column `name` removed: the result that read it is stale.
    let mut w = Writer::update(file.source().clone()).unwrap();
    w.add_result(&key("plain"), &about(), &[5_u32]).unwrap();
    w.remove(NAME).unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    assert_eq!(served(&file), [true, false, false, false, false, false]);
    assert_eq!(
        changed(&file, "from-plain"),
        [key("plain").section_name().unwrap()]
    );
    assert_eq!(changed(&file, "by-name"), [NAME]);
}

/// A digest or an identity holds only for the bytes it was computed from: a section
/// written again, even with a reference to the old record, has none (spec § 6).
#[test]
fn a_section_written_again_does_not_keep_the_digest_of_its_old_bytes() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    let age = w.column_digest(AGE).unwrap().unwrap();
    let key = ResultKey::new(id, "by-age", 1, true).unwrap();
    let reads_age = Provenance {
        inputs: vec![age.input(AGE)],
        ..about()
    };
    w.add_result(&key, &reads_age, &[2_u32]).unwrap();
    w.commit().unwrap();
    let mut w = Writer::update(reopen(w).source().clone()).unwrap();
    w.remove(AGE).unwrap();
    w.add_section(
        AGE,
        Kind::COLUMN,
        b"other values",
        Some("provenance/ingest"),
    )
    .unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    assert_eq!(file.column_digest(AGE).unwrap(), None);
    assert!(file.find_result(&key).unwrap().is_none());
    assert_eq!(
        file.graph_identity().unwrap(),
        id,
        "the graph's sections are as they were"
    );
    // The same for the lists: the record names other sections, so no identity.
    let mut w = Writer::update(file.source().clone()).unwrap();
    w.remove("adjacency.out.data").unwrap();
    w.add_section(
        "adjacency.out.data",
        Kind::ADJACENCY_DATA,
        b"other lists",
        Some("provenance/ingest"),
    )
    .unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    assert!(matches!(
        file.graph_identity(),
        Err(ContainerError::NoIdentity)
    ));
}

#[test]
fn values_of_every_type_round_trip_and_floats_are_canonical() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    let key = |op: &str| ResultKey::new(id, op, 1, true).unwrap();
    let n = 10_000_u32;
    let labels: Vec<u32> = (0..n).map(|i| i.wrapping_mul(2_654_435_761)).collect();
    let counts: Vec<u64> = (0..u64::from(n)).map(|i| i << 40 | i).collect();
    let singles = [1.5_f32, -0.0, f32::from_bits(0xFFC0_0001), f32::INFINITY];
    let doubles = [-0.0_f64, f64::from_bits(0x7FF0_0000_0000_0001), 1e-300];
    w.add_result(&key("labels"), &about(), &labels).unwrap();
    w.add_result(&key("counts"), &about(), &counts).unwrap();
    w.add_result(&key("singles"), &about(), &singles).unwrap();
    w.add_result(&key("doubles"), &about(), &doubles).unwrap();
    w.add_result::<u32>(&key("empty"), &about(), &[]).unwrap();
    w.commit().unwrap();
    let file = reopen(w);

    assert_eq!(find::<u32>(&file, &key("labels")), Some(labels.clone()));
    assert_eq!(find::<u64>(&file, &key("counts")), Some(counts));
    let bits = |v: Vec<f32>| v.into_iter().map(f32::to_bits).collect::<Vec<_>>();
    assert_eq!(
        bits(find::<f32>(&file, &key("singles")).unwrap()),
        [0x3FC0_0000, 0, 0x7FC0_0000, 0x7F80_0000]
    );
    let bits = |v: Vec<f64>| v.into_iter().map(f64::to_bits).collect::<Vec<_>>();
    assert_eq!(
        bits(find::<f64>(&file, &key("doubles")).unwrap()),
        [0, 0x7FF8_0000_0000_0000, 1e-300_f64.to_bits()]
    );
    assert_eq!(find::<u32>(&file, &key("empty")), Some(Vec::new()));

    // A part of the values, from anywhere.
    let stored = file.find_result(&key("labels")).unwrap().unwrap();
    for (first, len) in [(0, 1), (4095, 3), (9000, 1000), (n - 1, 1), (n, 0)] {
        let mut part = vec![0_u32; len];
        stored.read(u64::from(first), &mut part).unwrap();
        assert_eq!(part, labels[first as usize..first as usize + len]);
    }
    assert!(matches!(
        stored.read(u64::from(n), &mut [0_u32; 1]),
        Err(ContainerError::InvalidResult(_))
    ));
    assert!(matches!(
        stored.read(0, &mut [0_u64; 1]),
        Err(ContainerError::InvalidResult(_))
    ));
}

#[test]
fn storing_under_the_same_key_replaces_the_result() {
    let mut w = graph();
    let key = ResultKey::new(w.graph_identity().unwrap(), "degrees", 1, true).unwrap();
    w.add_result(&key, &about(), &[1_u32, 2, 3]).unwrap();
    w.commit().unwrap();
    let mut w = Writer::update(reopen(w).source().clone()).unwrap();
    w.add_result(&key, &about(), &[7_u64]).unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    assert_eq!(find::<u64>(&file, &key), Some(vec![7]));
    let results = file.entries().iter().filter(|e| e.kind == Kind::RESULT);
    assert_eq!(results.count(), 1);
    assert_eq!(file.entries().len(), GRAPH_SECTIONS + 2);
}

#[test]
fn what_cannot_be_a_result_key_or_record_is_refused() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    for reserved in [
        "graph",
        "version",
        "deterministic",
        "memory",
        "threads",
        "temp_dir",
        "progress",
    ] {
        assert!(matches!(
            ResultKey::new(id, "pagerank", 1, true)
                .unwrap()
                .with(reserved, "x"),
            Err(ContainerError::InvalidResult(_))
        ));
    }
    for operation in ["", "page/rank"] {
        assert!(matches!(
            ResultKey::new(id, operation, 1, true),
            Err(ContainerError::InvalidResult(_))
        ));
    }
    let key = ResultKey::new(id, "pagerank", 1, true).unwrap();
    let named = Provenance {
        operation: "other".into(),
        ..about()
    };
    assert!(matches!(
        w.add_result(&key, &named, &[1_u32]),
        Err(ContainerError::InvalidResult(_))
    ));
    let elsewhere = ResultKey::new(empty_graph(), "pagerank", 1, true).unwrap();
    assert!(matches!(
        w.add_result(&elsewhere, &about(), &[1_u32]),
        Err(ContainerError::InvalidResult(_))
    ));
    assert_eq!(w.entries().len(), GRAPH_SECTIONS, "nothing was added");
}

#[test]
fn a_damaged_result_gives_no_value_of_a_damaged_block() {
    let mut w = graph();
    let key = ResultKey::new(w.graph_identity().unwrap(), "degrees", 1, true).unwrap();
    w.add_result(&key, &about(), &[1_u32; 3000]).unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    let offset = file
        .entries()
        .iter()
        .find(|e| e.kind == Kind::RESULT)
        .unwrap()
        .offset;
    let damaged = |at: usize| {
        let mut image = file.source().clone().into_inner();
        image[usize::try_from(offset).unwrap() + at] ^= 1;
        Container::open(Mem::new(image)).unwrap()
    };
    // In the block of its header: it is not found.
    assert!(matches!(
        damaged(100).find_result(&key),
        Err(ContainerError::Read(ReadError::Damaged { .. }))
    ));
    // In another, which the look-up does not read: refused when that block is read.
    let file = damaged(9000);
    let stored = file.find_result(&key).unwrap().unwrap();
    let mut values = [0_u32; 1000];
    stored.read(0, &mut values).unwrap();
    assert_eq!(values, [1; 1000]);
    assert!(matches!(
        stored.read(2000, &mut values),
        Err(ContainerError::Read(ReadError::Damaged { .. }))
    ));
}

/// A section that another program wrote under `key`'s name, with `record` as its
/// provenance and `bytes` as its content; every hash is right.
fn planted(
    key: &ResultKey,
    kind: Kind,
    record: Option<&Provenance>,
    bytes: &[u8],
) -> Container<Mem> {
    let mut w = graph();
    let name = key.section_name().unwrap();
    let record_name = format!("{name}.provenance");
    if let Some(record) = record {
        w.add_provenance(&record_name, record).unwrap();
    }
    w.add_section(&name, kind, bytes, record.map(|_| record_name.as_str()))
        .unwrap();
    w.commit().unwrap();
    reopen(w)
}

/// The record a result stored under `key` holds.
fn record_of(key: &ResultKey) -> Provenance {
    Provenance {
        operation: key.operation().to_owned(),
        parameters: key.parameters().clone(),
        ..about()
    }
}

/// A result section: magic, value type, reserved, values.
fn result_bytes(code: u32, values: &[u8]) -> Vec<u8> {
    let mut out = b"EGRES\0\0\0".to_vec();
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(values);
    out
}

#[test]
fn a_planted_section_is_served_only_when_its_record_holds_the_key() {
    let id = graph().graph_identity().unwrap();
    let wanted = pagerank(id, 1, true);
    let other = pagerank(id, 2, true);
    let values = result_bytes(4, &1.5_f64.to_le_bytes());
    // Under the wanted key's name, with the wanted key's record: served.
    let file = planted(&wanted, Kind::RESULT, Some(&record_of(&wanted)), &values);
    assert_eq!(find::<f64>(&file, &wanted), Some(vec![1.5]));
    // The same name, with a record of another key: the name alone is never trusted.
    let file = planted(&wanted, Kind::RESULT, Some(&record_of(&other)), &values);
    assert!(file.find_result(&wanted).unwrap().is_none());
    assert!(file.find_result(&other).unwrap().is_none());
    // Another kind under a result's name, or no record: not a result.
    let file = planted(&wanted, Kind::PRIVATE, Some(&record_of(&wanted)), &values);
    assert!(file.find_result(&wanted).unwrap().is_none());
    let file = planted(&wanted, Kind::RESULT, None, &values);
    assert!(file.find_result(&wanted).unwrap().is_none());
}

#[test]
fn a_result_section_that_breaks_its_layout_is_refused() {
    let id = graph().graph_identity().unwrap();
    let key = pagerank(id, 1, true);
    let mut no_magic = result_bytes(4, &[0; 8]);
    no_magic[0] = b'X';
    for (what, bytes) in [
        (
            "shorter than its header",
            result_bytes(4, &[])[..15].to_vec(),
        ),
        ("no magic", no_magic),
        ("an unknown value type", result_bytes(9, &[0; 8])),
        ("value type 0", result_bytes(0, &[0; 8])),
        ("not a whole number of values", result_bytes(4, &[0; 12])),
        ("not a whole number of u32", result_bytes(1, &[0; 6])),
    ] {
        let file = planted(&key, Kind::RESULT, Some(&record_of(&key)), &bytes);
        assert!(
            matches!(
                file.find_result(&key),
                Err(ContainerError::InvalidResult(_))
            ),
            "{what}"
        );
    }
    // Reserved bytes are ignored (spec § 1).
    let mut reserved = result_bytes(1, &7_u32.to_le_bytes());
    reserved[12] = 1;
    let file = planted(&key, Kind::RESULT, Some(&record_of(&key)), &reserved);
    assert_eq!(find::<u32>(&file, &key), Some(vec![7]));
}

#[test]
fn a_result_keeps_its_parts_and_is_replaced_with_them() {
    let mut w = graph();
    let key = ResultKey::new(w.graph_identity().unwrap(), "communities", 1, true).unwrap();
    assert!(matches!(
        w.add_result_part(&key, "1/nodes", [1_u32]),
        Err(ContainerError::InvalidResult(_))
    ));
    w.add_result(&key, &about(), &[2_u64, 3]).unwrap();
    w.add_result_part(&key, "1/nodes", (0..5000_u32).map(|x| x * 3))
        .unwrap();
    let mut s = w
        .begin_result_part(&key, "1/quotient.data", Kind::RESULT_ADJACENCY_DATA)
        .unwrap();
    s.write(&bytes(9, 70)).unwrap();
    s.finish().unwrap();
    assert!(matches!(
        w.add_result_part(&key, "", [1_u32]),
        Err(ContainerError::InvalidResult(_))
    ));
    w.commit().unwrap();
    let file = reopen(w);
    let root = file.find_result(&key).unwrap().unwrap();
    let nodes = file.result_part(&root, "1/nodes").unwrap().unwrap();
    let mut values = vec![0_u32; 5000];
    nodes.read(0, &mut values).unwrap();
    assert!((0..5000_u32).zip(&values).all(|(i, &x)| x == 3 * i));
    assert_eq!(nodes.provenance(), root.provenance());
    assert!(file.result_part(&root, "2/nodes").unwrap().is_none());
    assert!(matches!(
        file.result_part(&root, "1/quotient.data"),
        Err(ContainerError::InvalidResult(_))
    ));
    let data = file.result_part_entry(&root, "1/quotient.data").unwrap();
    assert_eq!(data.kind, Kind::RESULT_ADJACENCY_DATA);
    // Listed once, with the bytes of its parts and its record; the parts are not results
    // of their own.
    let listed = file.results().unwrap();
    assert_eq!(listed.len(), 1);
    let record = file
        .get(&format!("{}.provenance", listed[0].name))
        .unwrap()
        .len;
    assert_eq!(listed[0].bytes, 16 + 16 + 16 + 4 * 5000 + 70 + record);
    assert_eq!(listed[0].form, everygraph_format::container::Form::Parts);
    assert_eq!(file.listed_result(&listed[0]).unwrap().len(), 2);
    // Storing again replaces the parts too.
    let mut w = Writer::update(file.source().clone()).unwrap();
    w.add_result(&key, &about(), &[1_u64, 3]).unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    let root = file.find_result(&key).unwrap().unwrap();
    assert!(file.result_part_entry(&root, "1/nodes").is_none());
    assert_eq!(file.entries().len(), GRAPH_SECTIONS + 2);
}

#[test]
fn a_part_of_another_record_is_not_served() {
    let mut w = graph();
    let key = ResultKey::new(w.graph_identity().unwrap(), "communities", 1, true).unwrap();
    w.add_result(&key, &about(), &[1_u64]).unwrap();
    let root = key.section_name().unwrap();
    w.add_provenance("other", &about()).unwrap();
    w.add_section(
        &format!("{root}/x"),
        Kind::RESULT,
        &bytes(1, 16),
        Some("other"),
    )
    .unwrap();
    w.add_section(&format!("{root}/y"), Kind::RESULT, &bytes(1, 16), None)
        .unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    let root = file.find_result(&key).unwrap().unwrap();
    assert!(file.result_part(&root, "x").unwrap().is_none());
    assert!(file.result_part(&root, "y").unwrap().is_none());
}

/// Only the records of results are listed as results: a record named like one outside
/// `results/`, one level deeper than a result, or without the domain of its columns is
/// not; one at a result's place with its domain is, and an empty result is empty.
#[test]
fn only_the_records_of_results_are_listed() {
    let mut w = graph();
    let id = w.graph_identity().unwrap();
    let domain = Provenance {
        parameters: [("schema.domain".to_owned(), "nodes".to_owned())].into(),
        ..about()
    };
    w.add_provenance("notes.provenance", &domain).unwrap();
    w.add_provenance("results/a/b/c.provenance", &domain)
        .unwrap();
    w.add_provenance("results/a/b.provenance", &about())
        .unwrap();
    w.add_result(&pagerank(id, 1, true), &about(), &[0.0_f64; 0])
        .unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    let listed: Vec<String> = file
        .results()
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    let stored = file.find_result(&pagerank(id, 1, true)).unwrap().unwrap();
    assert!(stored.is_empty());
    assert_eq!(listed, [stored.name()]);
    // Its bytes are its record's and those of every section under its name.
    let mut w = Writer::update(file.source().clone()).unwrap();
    w.add_provenance("results/a/d.provenance", &domain).unwrap();
    w.add_section("results/a/d/", Kind::PRIVATE, &[1; 10], None)
        .unwrap();
    w.commit().unwrap();
    let file = reopen(w);
    let record = file.get("results/a/d.provenance").unwrap().len;
    let listed = file.results().unwrap();
    let d = listed.iter().find(|r| r.name == "results/a/d").unwrap();
    assert_eq!(d.bytes, record + 10);
}
