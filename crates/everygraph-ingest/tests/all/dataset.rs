// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The files of a dataset in Parquet: which they are, in what order, and what tells one input
//! from another.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use everygraph_core::Memory;
use everygraph_ingest::parquet::{
    Dataset, Files, FindError, ParquetError, ParquetOptions, ParquetTable,
};
use everygraph_ingest::text::TimeUnit;
use everygraph_oracle::scratch::Dir;

use crate::parquet::{Key, rows_of_blocks};
use crate::support::parquet::{Values, columns, integers};

/// A folder of this name, removed on drop.
fn folder(name: &str) -> Dir {
    Dir::new(env!("CARGO_TARGET_TMPDIR"), &format!("dataset-{name}"))
}

/// Writes `bytes` to `path`, last written at a time that is always the same.
fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_772_000_000);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(at).unwrap();
}

/// The names of the files at `edges` in `dir`, in their order.
fn names(dir: &Path, edges: &str) -> Vec<String> {
    let (found, _held) = Dataset::find(&dir.join(edges), None, &Memory::unlimited()).unwrap();
    let name = |file| found.name(file);
    let within = |name: String| name[dir.display().to_string().len() + 1..].replace('\\', "/");
    (0..found.count()).map(name).map(within).collect()
}

/// A folder has the files that end in `.parquet`, at any depth, in the order of their paths, but
/// not those that programs keep for themselves; a pattern has those that it says. A link to a
/// folder is followed, and one to a folder that it is in ends no read.
#[test]
fn the_files_of_a_folder_and_of_a_pattern_are_in_the_order_of_their_paths() {
    let held = folder("order");
    let dir = held.path();
    let files = [
        "in/b.parquet",
        "in/a.PARQUET",
        "in/day=2/x/c.parquet",
        "in/day=10/c.parquet",
        "in/_day=1/c.parquet",
        "in/_temporary/c.parquet",
        "in/.hidden.parquet",
        "in/_metadata",
        "in/day=2/notes.txt",
        "elsewhere/e.parquet",
    ];
    for file in files {
        write(&dir.join(file), b"bytes");
    }
    let whole = [
        "in/_day=1/c.parquet",
        "in/a.PARQUET",
        "in/b.parquet",
        "in/day=10/c.parquet",
        "in/day=2/x/c.parquet",
    ];
    assert_eq!(names(dir, "in"), whole);
    assert_eq!(names(dir, "in/**/*.parquet").len(), 4);
    assert_eq!(names(dir, "in/day=?/*"), ["in/day=2/notes.txt"]);
    assert_eq!(names(dir, "in/day=*/**/c.*"), whole[3..]);
    assert_eq!(names(dir, "in/_*"), ["in/_metadata"]);
    let none = Dataset::find(&dir.join("in/*.csv"), None, &Memory::unlimited());
    assert!(matches!(none, Err(FindError::Empty(_))));
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(dir, dir.join("in/up")).unwrap();
        symlink("day=2", dir.join("in/again")).unwrap();
        symlink("../elsewhere", dir.join("in/other")).unwrap();
        symlink("nothing.parquet", dir.join("in/gone.parquet")).unwrap();
        assert_eq!(
            names(dir, "in"),
            [&whole[..], &["in/other/e.parquet"]].concat()
        );
        // A folder that is passed over by its own name is read by that of a link to it.
        symlink("_temporary", dir.join("in/today")).unwrap();
        symlink("b.parquet", dir.join("in/twice.parquet")).unwrap();
        let more = [
            "in/other/e.parquet",
            "in/today/c.parquet",
            "in/twice.parquet",
        ];
        assert_eq!(names(dir, "in"), [&whole[..], &more].concat());
    }
}

/// The table of the files at `edges`, with the weight `w` and the time `day` where `asked`, in
/// `unit`.
fn table(
    edges: &Path,
    asked: bool,
    unit: Option<TimeUnit>,
) -> Result<ParquetTable<Dataset>, ParquetError> {
    let (found, _held) = Dataset::find(edges, None, &Memory::unlimited()).unwrap();
    let options = ParquetOptions {
        weight: asked.then(|| "w".into()),
        time: asked.then(|| "day".into()),
        time_unit: unit,
        ..ParquetOptions::default()
    };
    ParquetTable::open(found, &options, &Memory::unlimited())
}

/// The names of the folders on the path of a file are columns of its rows, each file with its
/// own values, as they were before they were written as names: also those of the path that is
/// given, of a folder, a pattern or the file itself. The values that this path gives are of
/// what tells one input from another, where they are read.
#[test]
fn the_folders_of_a_file_are_columns_of_it_wherever_the_path_starts() {
    let held = folder("hive");
    let dir = held.path();
    let of = |source| Values::Int64(vec![source]);
    let schema = "message t { required int64 a; required int64 b; }";
    let file = |source| columns(schema, &[of(source), of(0)]);
    let (first, second) = (
        "in/day=2026-03-01/w=1.5/a.parquet",
        "in/day=2026-03-02%2000%3A00%3A01/w=2/b.parquet",
    );
    write(&dir.join(first), &file(1));
    write(&dir.join(second), &file(2));
    let day = 1_772_323_200_000_000;
    let both = [(1.5, day), (2.0, day + 86_401_000_000)];
    for (edges, want) in [
        ("in", &both[..]),
        ("in/day=2026-03-01", &both[..1]),
        ("in/day=2026-03-01/w=1.5", &both[..1]),
        ("in/day=2026-03-01/*/*.parquet", &both[..1]),
        (first, &both[..1]),
        ("in/day=*/w=?/*", &both[1..]),
    ] {
        let table = table(&dir.join(edges), true, None).unwrap();
        assert_eq!(table.read_of_folders().collect::<Vec<_>>(), ["w", "day"]);
        let (rows, _) = rows_of_blocks(&table).unwrap();
        let read = rows.iter().map(|row| {
            let weight = f64::from_bits(row.weight.unwrap());
            (weight, row.time.unwrap())
        });
        assert_eq!(read.collect::<Vec<_>>(), want, "{edges}");
    }

    write(&dir.join("in/day=2026-03-04/w=1.5/a.parquet"), &file(1));
    let identity = |day: &str, read: &[String]| {
        let edges = dir.join("in").join(day).join("w=1.5");
        let table = table(&edges, false, None).unwrap();
        let identity = table.files().identity(&edges, read, &Memory::unlimited());
        identity.unwrap().digest
    };
    let days = ["day=2026-03-01", "day=2026-03-04"];
    let same = |read: &[String]| identity(days[0], read) == identity(days[1], read);
    assert!(same(&[]) && same(&["w".into()]));
    assert!(!same(&["w".into(), "day".into()]));
}

/// A weight and a time of a folder with more digits than are kept are counted in each row of its files,
/// as those of a column are.
#[test]
fn a_value_of_a_folder_that_loses_digits_is_counted_in_each_row() {
    let held = folder("digits");
    let dir = held.path();
    let schema = "message t { required int64 a; required int64 b; }";
    for (folders, rows) in [
        ("w=9007199254740993/day=2026-03-01T00%3A00%3A00.1234567", 3),
        ("w=9007199254740994/day=2026-03-01T00%3A00%3A00.1234567", 5),
        ("w=1.10/day=2026-03-01T00%3A00%3A00.1234560", 7),
    ] {
        let of = |id| Values::Int64(vec![id; rows]);
        write(
            &dir.join("in").join(folders).join("a.parquet"),
            &columns(schema, &[of(1), of(2)]),
        );
    }
    let (_, summary) = rows_of_blocks(&table(&dir.join("in"), true, None).unwrap()).unwrap();
    let counts = (summary.rounded_weights, summary.truncated_times);
    assert_eq!((summary.rows, counts), (15, (3, 8)));
}

/// A weight may be a column of the files or the name of their folders. Where both have the name that
/// is asked for, the table is refused with the position of each, and a position reads the one or the
/// other in every file: the source of truth is the values, which are of 10 and more in the files. In
/// a file with more columns or fewer than the first one, it is never the other of the two.
#[test]
fn a_column_and_a_folder_of_one_name_are_two_and_never_the_one_for_the_other() {
    let held = folder("both");
    let dir = held.path();
    let first = [("from", 1), ("to", 2), ("w", 10)];
    let refused = |said: &str| Err(said.to_owned());
    for (case, second, of_files, of_folders) in [
        (
            "same",
            &[("from", 2), ("to", 3), ("w", 20)][..],
            Ok(vec![10.0, 20.0]),
            Ok(vec![2.0, 5.0]),
        ),
        (
            "more",
            &[("from", 2), ("to", 3), ("x", 7), ("w", 20)],
            refused("column 3 is x, and w in the first file"),
            Ok(vec![2.0, 5.0]),
        ),
        (
            "fewer",
            &[("from", 2), ("to", 3)],
            refused("it has 2 columns, so there is no column 3"),
            Ok(vec![2.0, 5.0]),
        ),
    ] {
        let edges = dir.join(case);
        write(&edges.join("w=2/a.parquet"), &integers(&first));
        write(&edges.join("w=5/b.parquet"), &integers(second));
        let weights = |asked: &str| {
            let (found, _held) = Dataset::find(&edges, None, &Memory::unlimited()).unwrap();
            let options = ParquetOptions {
                weight: Some(asked.to_owned()),
                ..ParquetOptions::default()
            };
            let table = ParquetTable::open(found, &options, &Memory::unlimited());
            let table = table.map_err(|e| match e {
                ParquetError::InFile { cause, .. } => *cause,
                e => e,
            })?;
            let (rows, _) = rows_of_blocks(&table)?;
            let weights = rows.iter().map(|row| f64::from_bits(row.weight.unwrap()));
            Ok(weights.collect::<Vec<_>>())
        };
        let said = |found: Result<_, ParquetError>| found.map_err(|e| e.to_string());
        assert_eq!(said(weights("3")), of_files, "{case}");
        assert_eq!(said(weights("4")), of_folders, "{case}");
        match weights("w") {
            Err(ParquetError::NameTwice(twice)) => {
                let found = (&twice.positions[..], &twice.folders[..], twice.option);
                let both = ["w=2".to_owned()];
                assert_eq!(found, (&[3, 4][..], &both[..], Some("weight")), "{case}");
            }
            other => panic!("{case}: {other:?}"),
        }
    }
}

/// The name of a folder is no end of an edge and no identifier of a node: where a column of the file
/// has the same one, in whatever place, it is that column, asked for or not. A file without the column
/// that the first one has is refused for that, also where its folder has the name.
#[test]
fn a_folder_with_the_name_of_an_end_or_of_an_identifier_leaves_the_column_to_it() {
    let held = folder("ends");
    let dir = held.path();
    let edges = dir.join("edges");
    write(
        &edges.join("to=8/id=5/a.parquet"),
        &integers(&[("from", 1), ("to", 2)]),
    );
    write(
        &edges.join("to=9/id=5/b.parquet"),
        &integers(&[("to", 3), ("from", 2)]),
    );
    for (names, id, asked) in [
        (["x", "node"], 1, None),
        (["x", "id"], 1, None),
        (["x", "id"], 1, Some("id")),
        (["x", "y"], 0, None),
    ] {
        let nodes = dir.join(format!("{}/id=5/a.parquet", names[1]));
        write(&nodes, &integers(&[(names[0], 1), (names[1], 1)]));
        for target in [None, Some("to"), Some("2")] {
            let memory = Memory::unlimited();
            let (found, _held) = Dataset::find(&edges, Some(&nodes), &memory).unwrap();
            let options = ParquetOptions {
                node_files: 1,
                node_id: asked.map(str::to_owned),
                target: target.map(str::to_owned),
                ..ParquetOptions::default()
            };
            let table = ParquetTable::open(found, &options, &memory).unwrap();
            let of_nodes = table.layout().nodes.as_ref().unwrap().id;
            assert_eq!(of_nodes, id, "{names:?}, {asked:?}");
            let (rows, _) = rows_of_blocks(&table).unwrap();
            let ends = rows.into_iter().map(|row| (row.source, row.target));
            let of = |(source, target)| (Key::Signed(source), Key::Signed(target));
            // The first row is the one node, at both ends.
            let there = [(1, 1), (1, 2), (2, 3)].map(of);
            assert!(ends.eq(there), "{names:?}, {target:?}");
        }
    }
    let fewer = &integers(&[("from", 1), ("x", 2)]);
    write(&edges.join("to=9/id=5/c.parquet"), fewer);
    match table(&edges, false, None) {
        Err(ParquetError::InFile { cause, .. }) => {
            let said = "it has no column named to, as the first file has";
            assert_eq!(cause.to_string(), said);
        }
        other => panic!("{:?}", other.map(drop)),
    }
}

/// A weight or a time that is of one type in a file and of another in the next is refused, with
/// the file, the column and both types.
#[test]
fn a_column_of_another_type_in_a_later_file_is_named_with_both_types() {
    let held = folder("types");
    let dir = held.path();
    let ends = "required int64 a; required int64 b;";
    let one = || Values::Int64(vec![1]);
    let of_unit = |unit: &str| {
        let schema = format!(
            "message t {{ {ends} required int64 day (TIMESTAMP({unit},true)); required int64 w; }}"
        );
        columns(&schema, &[one(), one(), one(), one()])
    };
    write(&dir.join("units/a.parquet"), &of_unit("MILLIS"));
    write(&dir.join("units/b.parquet"), &of_unit("MICROS"));
    let plain = columns(
        &format!("message t {{ {ends} required int64 w; }}"),
        &[one(), one(), one()],
    );
    write(&dir.join("folders/day=5/a.parquet"), &plain);
    write(&dir.join("folders/day=2024-03-01/a.parquet"), &plain);
    for (edges, last, said) in [
        (
            "units",
            "b.parquet",
            "day is INT64 (timestamp in us), and INT64 (timestamp in ms) in the first file",
        ),
        (
            "folders",
            "a.parquet",
            "day is a number in the name of a folder, and a date in the name of a folder in the \
             first file",
        ),
    ] {
        let error = table(&dir.join(edges), true, None).unwrap_err();
        let ParquetError::InFile { file, cause } = &error else {
            panic!("{error:?}")
        };
        assert!(file.ends_with(last), "{file}");
        assert_eq!(cause.to_string(), said);
    }
}

/// Two datasets are one input when their files have the same names, bytes, times and ends, and
/// the same ones are of nodes. A file that changes once it was found is refused.
#[test]
fn a_dataset_is_told_from_another_by_its_files() {
    let held = folder("identity");
    let dir = held.path();
    write(&dir.join("in/a.parquet"), b"one");
    write(&dir.join("in/b.parquet"), b"two");
    let memory = Memory::unlimited();
    let edges = dir.join("in");
    let nodes = dir.join("in/a.parquet");
    let identity = |nodes: Option<&Path>| {
        let (found, _held) = Dataset::find(&edges, nodes, &memory).unwrap();
        found.identity(&edges, &[], &memory).unwrap()
    };
    let first = identity(None);
    assert_eq!(first, identity(None));
    assert_eq!(first.bytes, 6);
    // The same two files, the first of nodes.
    let (found, _held) = Dataset::find(&dir.join("in/b.parquet"), Some(&nodes), &memory).unwrap();
    let apart = found.identity(&edges, &[], &memory).unwrap();
    let mut digests = vec![first.digest, identity(Some(&nodes)).digest, apart.digest];
    // The same bytes at the same time, in other places; then under another name.
    write(&dir.join("in/a.parquet"), b"two");
    write(&dir.join("in/b.parquet"), b"one");
    digests.push(identity(None).digest);
    fs::rename(dir.join("in/a.parquet"), dir.join("in/c.parquet")).unwrap();
    digests.push(identity(None).digest);
    write(&dir.join("in/c.parquet"), b"onetwo");
    digests.push(identity(None).digest);
    for (at, digest) in digests.iter().enumerate() {
        assert!(!digests[..at].contains(digest), "{at}");
    }

    let (found, _held) = Dataset::find(&edges, None, &memory).unwrap();
    assert!(found.open(1).is_ok());
    fs::write(dir.join("in/c.parquet"), b"onetw!").unwrap();
    assert!(matches!(found.open(1), Err(ParquetError::Changed)));
}
