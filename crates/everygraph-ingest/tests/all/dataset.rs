// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The files of a dataset in Parquet: which they are, in what order, and what tells one input
//! from another.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use everygraph_core::Memory;
use everygraph_ingest::parquet::{Dataset, Files, FindError, ParquetError};
use everygraph_oracle::scratch::Dir;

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
        found.identity(&edges, &memory).unwrap()
    };
    let first = identity(None);
    assert_eq!(first, identity(None));
    assert_eq!(first.bytes, 6);
    // The same two files, the first of nodes.
    let (found, _held) = Dataset::find(&dir.join("in/b.parquet"), Some(&nodes), &memory).unwrap();
    let apart = found.identity(&edges, &memory).unwrap();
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
