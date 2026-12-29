// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A graph file as both surfaces open it: [`map`] holds the commit that it read first, so a
//! later commit changes no mapped byte and nothing of what is opened; [`GraphFile`] knows its
//! path, its data part and the file for the results committed after it was mapped; [`keep`]
//! commits a result under the identity of the graph it was computed on, and refuses a file that
//! holds another graph or another writer, at once. The source of truth is the container read
//! again from the file.

use std::path::{Path, PathBuf};

use everygraph_core::{Budget, ByteSource, Memory, MemorySource, ReadMode, ReadModes};
use everygraph_engine::planner::{self, Request};
use everygraph_engine::run::{self, Call, Session, Table};
use everygraph_format::container::{Container, Kind, RESULTS, Writer};
use everygraph_host::{DataParts, GraphFile, MapError, keep, map};
use everygraph_ingest::build::OUT_INDEX;
use everygraph_io::{FileSink, MmapSource, memory_backed};
use everygraph_kernels::operation::Value as ArgValue;

/// A ring of `n` nodes, as the bytes of a committed graph file.
fn ring(n: u32) -> Vec<u8> {
    let offsets: Vec<u64> = (0..=u64::from(n)).map(|i| 2 * i).collect();
    let targets: Vec<u32> = (0..n)
        .flat_map(|i| {
            let (a, b) = ((i + n - 1) % n, (i + 1) % n);
            [a.min(b), a.max(b)]
        })
        .collect();
    everygraph_fixtures::file::undirected(&offsets, &targets)
        .into_sink()
        .into_inner()
}

/// The ring of `n` nodes written to `name` in a fresh directory of the test `test`.
fn ring_file(test: &str, n: u32) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("graph")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("g.eg");
    std::fs::write(&path, ring(n)).unwrap();
    path
}

/// The graph file at `path`, opened for calls.
fn open(path: &Path) -> GraphFile<MmapSource> {
    let (on, file) = map(path).unwrap();
    GraphFile::open(file, Some((path.to_path_buf(), on)), &Memory::unlimited()).unwrap()
}

/// Commits a section `name` of `bytes` to the file at `path`, without the sections `removed`, as
/// another writer would.
fn commit_section(path: &Path, name: &str, bytes: &[u8], removed: &[&str]) {
    let mut w = Writer::update(FileSink::open(path).unwrap()).unwrap();
    for section in removed {
        w.remove(section).unwrap();
    }
    w.add_section(name, Kind::RESULT, bytes, None).unwrap();
    w.commit().unwrap();
}

/// The result of `op` on `file`, computed in memory.
fn computed<S: ByteSource + Sync>(file: &GraphFile<S>, op: &Call) -> Table {
    let mut parts = DataParts::of(file, None, op).unwrap();
    parts.open(&Memory::unlimited()).unwrap();
    let root = planner::process_ledger(1 << 40, everygraph_io::PAGES).unwrap();
    let mut session = Session::new();
    let machine = everygraph_host::machine(None);
    let plan = parts
        .plan(op, &session, Request::default(), (&root, 0), &machine)
        .unwrap();
    let grant = plan.admit(&root, &mut session).unwrap();
    run::execute(
        grant.plan(),
        &parts.lists(),
        &grant.memory(),
        &mut session,
        &|_| {},
        None,
    )
    .unwrap()
}

/// A file that another process commits to while it is opened is read as at the first reading of
/// its header, whole: the later commit here removes the graph. It kills an opening that reads the
/// header again through the map.
#[test]
fn a_map_holds_the_committed_part_and_a_later_commit_changes_none_of_it() {
    let path = ring_file("map", 64);
    let (on, file) = map::<MmapSource>(&path).unwrap();
    let mapped = file.source();
    let before = mapped.mapped().to_vec();
    let bytes = std::fs::read(&path).unwrap();
    let range = Container::open(MemorySource::new(bytes.clone()))
        .unwrap()
        .stable_range();
    let range = usize::try_from(range.start).unwrap()..usize::try_from(range.end).unwrap();
    assert_eq!(before, bytes[range], "the map holds the stable range");
    commit_section(&path, "test/later", &[7; 4096], &[OUT_INDEX]);
    assert_eq!(mapped.mapped(), before, "a mapped byte changed");
    let (_, again) = map::<MmapSource>(&path).unwrap();
    assert!(
        again.source().mapped().len() > before.len(),
        "the new commit is mapped"
    );
    assert!(again.get("test/later").is_some() && again.get(OUT_INDEX).is_none());
    let opened = GraphFile::open(file, Some((path, on)), &Memory::unlimited()).unwrap();
    let at = opened.graph().container();
    assert_eq!((at.generation(), opened.facts().nodes), (1, 64));
    assert!(at.get("test/later").is_none());
}

/// Whether a map error is the one a case expects.
type Expected = fn(&MapError) -> bool;

#[test]
fn what_is_not_a_committed_container_is_not_mapped() {
    let dir = ring_file("not-mapped", 4);
    let dir = dir.parent().unwrap();
    let text = dir.join("edges.txt");
    std::fs::write(&text, "a b\n").unwrap();
    let cases: [(&Path, Expected); 3] = [
        (
            dir,
            |e| matches!(e, MapError::Io(e) if e.kind() == std::io::ErrorKind::IsADirectory),
        ),
        (
            &dir.join("missing.eg"),
            |e| matches!(e, MapError::Io(e) if e.kind() == std::io::ErrorKind::NotFound),
        ),
        (&text, |e| matches!(e, MapError::Container(_))),
    ];
    for (path, expected) in cases {
        let e = map::<MmapSource>(path).err().unwrap();
        assert!(expected(&e), "{}: {e:?}", path.display());
    }
}

#[test]
fn a_graph_file_knows_its_path_its_data_part_its_resident_pages_and_reads_later_commits() {
    let path = ring_file("graph-file", 100);
    let file = open(&path);
    assert_eq!(file.path(), Some(path.as_path()));
    assert_eq!(file.facts().nodes, 100);
    assert_eq!(file.facts().edges, 100);
    assert!(!file.facts().directed);
    let data = file.graph().data().unwrap();
    let (stream, _) = file.stream().unwrap().stream(ReadMode::Buffered);
    let bytes = |s: &dyn ByteSource| {
        let mut buf = vec![0; usize::try_from(s.len()).unwrap()];
        s.read_at(0, &mut buf).unwrap();
        buf
    };
    assert_eq!(
        bytes(stream),
        bytes(&data),
        "the stream reads the data part"
    );
    // The pages of the file that the process holds through its map, which opening the
    // graph read, are counted where the system counts them, and no more than the file.
    if cfg!(target_os = "linux") && !memory_backed(path.parent().unwrap()) {
        let resident = file.resident().unwrap();
        let most = std::fs::metadata(&path)
            .unwrap()
            .len()
            .next_multiple_of(1 << 16);
        assert!(resident > 0 && resident <= most, "{resident} of {most}");
    }
    // The pages of a file held in memory are resident too, but the system cannot drop
    // them: they are not counted.
    let shm = Path::new("/dev/shm");
    if memory_backed(shm) {
        let held = shm.join(format!("everygraph-host-graph-{}.eg", std::process::id()));
        std::fs::copy(&path, &held).unwrap();
        let resident = open(&held).resident();
        std::fs::remove_file(&held).unwrap();
        assert_eq!(resident, None);
    }
    commit_section(&path, "test/later", &[1; 16], &[]);
    let reread = Container::open(file.reread().unwrap()).unwrap();
    assert!(reread.entries().iter().any(|e| &*e.name == "test/later"));
    // A graph in memory has no file.
    let bytes = Container::open(MemorySource::new(ring(100))).unwrap();
    let memory = GraphFile::open(bytes, None, &Memory::unlimited()).unwrap();
    assert_eq!(memory.path(), None);
    assert!(memory.stream().is_none() && memory.reread().is_none());
    assert_eq!(memory.resident(), None);
    assert_eq!(memory.facts().nodes, 100);
}

#[test]
fn a_kept_result_is_found_again_under_its_graph_with_this_engine_named() {
    let path = ring_file("keep", 50);
    let file = open(&path);
    let op = everygraph_engine::call("pagerank", []).unwrap();
    let output = computed(&file, &op);
    keep(&file, &op, &output, Some(1), &Memory::unlimited()).unwrap();
    let (_, kept) = map::<MmapSource>(&path).unwrap();
    assert!(
        run::kept(&kept, &op, false, 50).unwrap().is_some(),
        "the result is served"
    );
    let record = kept
        .entries()
        .iter()
        .find(|e| e.name.starts_with(RESULTS) && e.kind == Kind::COLUMN)
        .unwrap();
    let record = kept.provenance(&record.name).unwrap().unwrap();
    assert_eq!(
        record.engine,
        format!("everygraph {}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(record.started, Some(1));
    assert!(record.finished.is_some());
}

#[test]
fn a_result_is_not_kept_without_its_graph_file() {
    let op = everygraph_engine::call("pagerank", []).unwrap();
    // A graph in memory.
    let bytes = Container::open(MemorySource::new(ring(10))).unwrap();
    let memory = GraphFile::open(bytes, None, &Memory::unlimited());
    let memory = memory.unwrap();
    let output = computed(&memory, &op);
    let refused = keep(&memory, &op, &output, None, &Memory::unlimited());
    assert_eq!(refused.unwrap_err(), "the graph is not in a file");

    // A file replaced by another graph while the result was computed. Windows does not
    // rename over a file that is mapped.
    if cfg!(unix) {
        let path = ring_file("replaced", 10);
        let file = open(&path);
        let other = path.with_extension("new");
        std::fs::write(&other, ring(11)).unwrap();
        std::fs::rename(&other, &path).unwrap();
        let refused = keep(&file, &op, &output, None, &Memory::unlimited()).unwrap_err();
        assert_eq!(
            refused,
            format!(
                "{} was replaced by another graph while the result was computed",
                path.display()
            )
        );
        let (_, unchanged) = map::<MmapSource>(&path).unwrap();
        assert!(
            !unchanged
                .entries()
                .iter()
                .any(|e| e.name.starts_with(RESULTS))
        );
    }

    // A file that another writer holds: refused at once, with what the sink says.
    let path = ring_file("held", 10);
    let file = open(&path);
    let held = FileSink::open(&path).unwrap();
    let expected = FileSink::open(&path).err().unwrap().to_string();
    let refused = keep(&file, &op, &output, None, &Memory::unlimited()).unwrap_err();
    assert_eq!(refused, expected);
    drop(held);
    keep(&file, &op, &output, None, &Memory::unlimited()).unwrap();
}

/// The plans of a session count what its open graph holds of the budget by the facts of the
/// file: all that it holds, with the values of its blocks. It kills the facts without them, whose
/// runs would pass their budget by that much.
#[test]
fn the_facts_of_an_open_graph_count_all_that_it_holds() {
    for (i, family) in crate::damage::families().into_iter().enumerate() {
        let bytes = crate::damage::written(i, family);
        let budget = std::sync::Arc::new(Budget::new(u64::MAX));
        let memory = Memory::from(std::sync::Arc::clone(&budget));
        let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
        let file = GraphFile::open(file, None, &memory).unwrap();
        assert_eq!(file.facts().held, budget.used(), "family {i}");
        // What a call opens of the results that the file has now, and of the events.
        for op in ["degrees", "components"] {
            let op = everygraph_engine::call(op, []).unwrap();
            let results = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let mut parts = DataParts::of(&file, Some(results), &op).unwrap();
            let counted = file.facts().held + parts.held();
            parts.open(&memory).unwrap();
            assert_eq!(counted, budget.used(), "family {i}");
        }
    }
}

/// The memory of a keep refused at each place that asks for some, once the first section is
/// written, that of the record, too: the file has its bytes of before. On Windows, which does
/// not shorten a file that is mapped, as the open graph does, more may follow them, and the next
/// keep writes over it.
#[test]
fn a_keep_that_memory_refuses_between_two_sections_leaves_the_file_as_it_was() {
    // The bitmap of a nullable column holds more than the values of the blocks before it.
    let path = ring_file("refused", 20_000);
    let file = open(&path);
    let op = everygraph_engine::call("bfs", [("source", ArgValue::Node(0))]).unwrap();
    let output = computed(&file, &op);
    let before = std::fs::read(&path).unwrap();
    let mut refused = String::new();
    for bytes in (0..).step_by(50) {
        let little = Memory::from(std::sync::Arc::new(Budget::new(bytes)));
        match keep(&file, &op, &output, None, &little) {
            Ok(_) => break,
            Err(e) => refused += &e,
        }
        let after = std::fs::read(&path).unwrap();
        assert!(after.starts_with(&before), "the file changed");
        assert!(
            cfg!(windows) || after.len() == before.len(),
            "the file is longer"
        );
    }
    for held in ["the values of the blocks", "a validity bitmap"] {
        assert!(refused.contains(held), "{refused}");
    }
}

/// The plan's figure for the room of a kept result is no less than what the file grows
/// by, and at most eight blocks more, also when the table of contents, which each commit
/// writes again, has the sections of many results.
#[test]
fn the_room_of_a_kept_result_holds_what_the_file_grows_by() {
    let path = ring_file("room", 3000);
    let full = everygraph_core::Storage {
        memory_backed: false,
        free_bytes: Some(0),
    };
    let machine = planner::Machine {
        storage: Some(full),
        ..everygraph_host::machine(None)
    };
    let mut calls: Vec<Call> = ["kcore", "components", "triangles"]
        .map(|name| everygraph_engine::call(name, []).unwrap())
        .into();
    calls.extend((1..=20).map(|i| {
        let damping = ArgValue::Real(f64::from(i) / 40.0);
        everygraph_engine::call("pagerank", [("damping", damping)]).unwrap()
    }));
    let memory = Memory::unlimited();
    for op in calls {
        let file = open(&path);
        let output = computed(&file, &op);
        let parts = DataParts::of(&file, None, &op).unwrap();
        let root = planner::process_ledger(1 << 40, everygraph_io::PAGES).unwrap();
        let plan = parts
            .plan(
                &op,
                &Session::new(),
                Request::default(),
                (&root, 0),
                &machine,
            )
            .unwrap();
        let doc = everygraph_host::document::plan(&plan);
        let room = doc["output"]["unkept"]["needs_bytes"].as_u64().unwrap();
        let length = || std::fs::metadata(&path).unwrap().len();
        let before = length();
        keep(&file, &op, &output, Some(1), &memory).unwrap();
        let grown = length() - before;
        assert!(
            (grown..=grown + 8 * 4096).contains(&room),
            "{}: {grown} bytes for {room}",
            op.name()
        );
    }
}
