// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One changed bit in a section of a graph file: each operation of the registry gives what it
//! gives on the whole file, or says which section is damaged
//! (`docs/spec/eg-container.md` § 7). On a graph of each family of the oracle, in memory and
//! from the drive, at 1 and at 16 threads.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{Read as _, Seek, SeekFrom, Write as _};
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use everygraph_core::{Memory, MemorySource, NodeId, ReadError, ReadMode, index};
use everygraph_engine::planner::{self, Force, Machine, Origin, Request};
use everygraph_engine::run::{self, Call, RunError, Session};
use everygraph_format::container::{Container, ContainerError, Provenance};
use everygraph_host::{DataParts, FileError, GraphFile, MapError, PlanError, keep, map};
use everygraph_ingest::build::{self, BuildOptions, Duplicates, GraphOptions, SelfLoops, Silent};
use everygraph_ingest::graph::OpenError;
use everygraph_ingest::ids::{DictionaryError, Key, MemoryScratch, OwnedKey};
use everygraph_ingest::text::{TextOptions, TextReader};
use everygraph_io::MmapSource;
use everygraph_kernels::edge_map::Error as KernelError;
use everygraph_kernels::operation::{Regime, Type, Value};
use everygraph_oracle::generators::{Decorations, Family, GraphSpec, Weights, generate};
use everygraph_oracle::graph::Semantics;
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::tier::tier;

/// A graph of each family, with sections of many blocks where the family has room for them.
pub(crate) fn families() -> Vec<Family> {
    let (n, m) = (5_000, 15_000);
    vec![
        Family::Empty,
        Family::Isolates { n },
        Family::SingleEdge,
        Family::Path { n },
        Family::Cycle { n },
        Family::Star { n },
        Family::Clique { n: 150 },
        Family::Grid { rows: 70, cols: 70 },
        Family::Tree { n },
        Family::Gnm { n, m },
        Family::Gnp {
            n: 200,
            permille: 500,
        },
        Family::PowerLaw {
            n,
            m,
            exponent_tenths: 21,
        },
        Family::Planted {
            blocks: 40,
            size: 40,
            p_in_permille: 300,
            p_out_permille: 5,
        },
        Family::HubNearChunk {
            chunk: 4096,
            delta: 1,
        },
        Family::BlockAligned {
            degree: 64,
            copies: 20,
        },
        Family::SparseIds {
            n: (1 << 14) + 256,
            extra: 32,
        },
        Family::HubHeavy {
            hubs: 8,
            degree: 1_000,
            body: n,
        },
        Family::Union {
            parts: vec![
                Family::Clique { n: 60 },
                Family::Path { n: 900 },
                Family::Isolates { n: 900 },
                Family::Star { n: 900 },
            ],
        },
    ]
}

/// A graph file and the calls that are made on it.
struct Subject {
    path: PathBuf,
    /// The name of each section, with its bytes in the file: those that were given, and the
    /// values of its blocks after them.
    sections: Vec<(String, Range<u64>)>,
    calls: Vec<Call>,
}

/// The way of a call: from memory or from the drive, on so many threads.
type Way = (Regime, usize);

const WAYS: [Way; 4] = [
    (Regime::InMemory, 1),
    (Regime::InMemory, 16),
    (Regime::Streamed, 1),
    (Regime::Streamed, 16),
];

/// What a call gives.
#[derive(Clone, Debug, PartialEq)]
enum Answer {
    /// The rows with their identifiers, and the facts, as text.
    Rows(String),
    /// The operation does not run on this graph; why.
    Cannot(String),
    /// The section that is damaged.
    Damaged(String),
}

/// Why there is no answer.
#[derive(Debug)]
enum Failure {
    Open(FileError),
    Parts(OpenError),
    Plan(PlanError),
    Run(RunError),
    Key(DictionaryError),
}

impl Failure {
    /// The damaged section that it names, or why the operation cannot run here.
    fn answer(self) -> Answer {
        let read = match self {
            Self::Run(RunError::Unsupported(why)) => return Answer::Cannot(why.code().to_owned()),
            Self::Run(RunError::Refused(why)) => return Answer::Cannot(format!("{:?}", why.why)),
            Self::Open(FileError::Open(OpenError::Read(e)))
            | Self::Parts(OpenError::Read(e))
            | Self::Plan(PlanError::Run(RunError::Stored(ContainerError::Read(e))))
            | Self::Run(RunError::Stored(ContainerError::Read(e)))
            | Self::Run(RunError::Kernel(KernelError::Read(e)))
            | Self::Key(DictionaryError::Read(e)) => e,
            // The rest of a section that is checked when the graph is opened.
            Self::Open(FileError::Open(OpenError::Corrupt {
                section: Some(section),
                ..
            })) => return Answer::Damaged(section),
            e => panic!("{e:?}"),
        };
        match read {
            ReadError::Damaged { section } => Answer::Damaged(section.to_string()),
            e => panic!("{e:?}"),
        }
    }
}

/// The identifier of node `v` in the input: a number in one half of the graphs, a text in the
/// other.
fn name(numbers: bool, v: u32) -> String {
    if numbers {
        (u64::from(v) * 1_000_003).to_string()
    } else {
        format!("https://example.org/{v}")
    }
}

/// The graph file of the `i`th family: with weights and times, directed in one half of the
/// families.
pub(crate) fn written(i: usize, family: Family) -> Vec<u8> {
    let directed = i % 2 == 1;
    let graph = generate(&GraphSpec {
        name: format!("{i}"),
        family,
        directed,
        decorations: Decorations {
            reciprocal_permille: if directed { 300 } else { 0 },
            parallel: 200,
            weights: Weights::Dyadic,
            timestamps: true,
            shuffle_ids: true,
            ..Decorations::default()
        },
        semantics: Semantics::default(),
        seed: 1141 + i as u64,
    });
    // An edge list holds a node without edges as a row from it to itself, which is dropped.
    let (weights, times) = (graph.weight.unwrap(), graph.time.unwrap());
    let rows = (graph.src.iter().zip(&graph.dst))
        .zip(weights.iter().zip(&times))
        .map(|((&u, &v), (&w, &t))| (u, v, w, t));
    let mut text = "from\tto\tw\tat\n".to_owned();
    for (u, v, w, t) in rows.chain((0..graph.n).map(|v| (v, v, 1.0, 0))) {
        let (u, v) = (name(i % 4 < 2, u), name(i % 4 < 2, v));
        writeln!(text, "{u}\t{v}\t{w}\t{t}").unwrap();
    }

    let options = TextOptions {
        weight: Some("w".into()),
        time: Some("at".into()),
        ..TextOptions::default()
    };
    let reader = TextReader::open_within(
        MemorySource::new(text.as_bytes()),
        &options,
        &Memory::unlimited(),
    )
    .unwrap();
    let semantics = GraphOptions {
        directed,
        self_loops: SelfLoops::Drop,
        duplicates: Duplicates::Events,
    };
    let record = Provenance {
        parameters: build::parameters(&semantics, reader.layout()),
        ..Provenance::default()
    };
    let options = BuildOptions::new(semantics, NonZeroUsize::new(4).unwrap());
    let (memory, sink) = (Memory::unlimited(), MemorySource::new(Vec::new()));
    let built = build::build(&reader, &options, &memory, &MemoryScratch, sink, &Silent).unwrap();
    built.commit(record).unwrap().0.into_inner()
}

/// The file of [`written`] in `dir`, with three kept results.
fn subject(dir: &Path, i: usize, family: Family) -> Subject {
    let path = dir.join(format!("{i}.eg"));
    std::fs::write(&path, written(i, family)).unwrap();

    let file = open(&path).unwrap();
    let (nodes, weight) = (file.graph().nodes(), file.graph().weight());
    let mut calls = Vec::new();
    for entry in everygraph_engine::operations() {
        let source = |v| {
            (entry.params.iter())
                .filter(|p| p.ty == Type::Node && p.default.is_none())
                .map(move |p| (p.name, Value::Node(v)))
        };
        if nodes == 0 && source(0).next().is_some() {
            continue;
        }
        calls.push(entry.call(source(nodes / 2)).unwrap());
        // With the weights of the file, and once more with a result that the file keeps.
        if let Some(p) = entry.params.iter().find(|p| p.name == "weight") {
            calls.push(
                calls
                    .last()
                    .unwrap()
                    .with(p.name, p.weight_of(weight))
                    .unwrap(),
            );
        }
        let kept = match entry.name {
            "pagerank" => ("damping", Value::Real(0.5)),
            "communities" => ("resolution", Value::Real(0.5)),
            "bfs" => ("source", Value::Node(nodes / 3)),
            _ => continue,
        };
        let kept = calls.last().unwrap().with(kept.0, kept.1).unwrap();
        let output = computed(&file, &kept, (Regime::InMemory, 4), ReadMode::Buffered).unwrap();
        keep(&file, &kept, &output, Some(0), &Memory::unlimited()).unwrap();
        calls.push(kept);
    }
    drop(file);

    let file = Container::open(MemorySource::new(std::fs::read(&path).unwrap())).unwrap();
    // The table of contents that was replaced ends the section before it, and the last ends
    // what is committed.
    let mut starts: Vec<u64> = file.entries().iter().map(|e| e.offset).collect();
    starts.push(file.committed_len());
    starts.sort_unstable();
    let sections = (file.entries().iter())
        .map(|e| {
            let next = starts.iter().find(|&&s| s > e.offset).unwrap();
            // At the most the values of the blocks and those of their pages, with padding.
            let most = e.offset + e.len + (e.len / 4096 + 2) * 9 + 4096;
            (e.name.to_string(), e.offset..most.min(*next))
        })
        .collect();
    Subject {
        path,
        sections,
        calls,
    }
}

fn open(path: &Path) -> Result<GraphFile<MmapSource>, FileError> {
    let (on, file) = map(path).unwrap_or_else(|e: MapError| panic!("{e:?}"));
    let disk = Some((path.to_path_buf(), on));
    GraphFile::open(file, disk, &Memory::unlimited())
}

fn computed(
    file: &GraphFile<MmapSource>,
    call: &Call,
    (regime, threads): Way,
    read_mode: ReadMode,
) -> Result<run::Table, Failure> {
    let threads = NonZeroUsize::new(threads).unwrap();
    // A result that is kept, and an operation that reads no list, have no regime to choose.
    let force = |regime| Force {
        regime,
        read_mode: regime.and(Some(read_mode)),
        threads: Some(threads),
        ..Force::default()
    };
    let mut parts = DataParts::of(file, None, call).map_err(Failure::Parts)?;
    parts.open(&Memory::unlimited()).map_err(Failure::Parts)?;
    let root = planner::process_ledger(1 << 40, everygraph_io::PAGES).unwrap();
    let mut session = Session::new();
    static MACHINE: OnceLock<Machine> = OnceLock::new();
    let machine = MACHINE.get_or_init(|| everygraph_host::machine(None));
    let plan = |session: &Session, regime| {
        let request = Request {
            threads: Some((threads, Origin::Argument)),
            force: force(regime),
            ..Request::default()
        };
        parts.plan(call, session, request, (&root, 0), machine)
    };
    let streams = regime == Regime::Streamed;
    let mut chosen = plan(&session, streams.then_some(regime)).map_err(Failure::Plan)?;
    if streams && chosen.refusal().is_some() {
        chosen = plan(&session, None).map_err(Failure::Plan)?;
    }
    let grant = chosen
        .admit(&root, &mut session)
        .map_err(|p| Failure::Run(RunError::Refused(Box::new(p.refusal().unwrap().clone()))))?;
    let memory = grant.memory();
    run::execute(
        grant.plan(),
        &parts.lists(),
        &memory,
        &mut session,
        &|_| {},
        None,
    )
    .map_err(Failure::Run)
}

/// What `call` gives, as a surface shows it: the values of each row, the facts, and the
/// identifiers of some rows, each looked up again.
fn answer(
    file: &GraphFile<MmapSource>,
    call: &Call,
    way: Way,
    read_mode: ReadMode,
) -> Result<String, Failure> {
    let table = computed(file, call, way, read_mode)?;
    let mut text = String::new();
    for (spec, column, valid) in table.columns() {
        writeln!(text, "{} {column:?} {valid:?}", spec.name).unwrap();
    }
    for (fact, value) in table.facts() {
        writeln!(text, "{} {value}", fact.name).unwrap();
    }
    let memory = Memory::unlimited();
    let ids = file.graph().dictionary(&memory).map_err(Failure::Key)?;
    for id in (0..file.graph().nodes()).step_by(1 + file.graph().nodes() as usize / 64) {
        let key = ids.key(NodeId::new(id)).map_err(Failure::Key)?;
        let again = match &key {
            OwnedKey::Int(v) => ids.find(Key::Int(*v)),
            OwnedKey::UInt(v) => ids.find(Key::UInt(*v)),
            OwnedKey::Text(v) => ids.find(Key::from(v.as_str())),
            OwnedKey::Bytes(v) | OwnedKey::NotUtf8(v) => ids.find(Key::Bytes(v)),
        };
        writeln!(text, "{id} {key} {:?}", again.map_err(Failure::Key)?).unwrap();
    }
    Ok(text)
}

impl Subject {
    /// What each call gives on the file as it is now, the graph opened once for all.
    fn answers(&self, way: Way, read_mode: ReadMode) -> Vec<Answer> {
        let answer_of =
            |result: Result<String, Failure>| result.map_or_else(Failure::answer, Answer::Rows);
        match open(&self.path) {
            Ok(file) => (self.calls.iter())
                .map(|call| answer_of(answer(&file, call, way, read_mode)))
                .collect(),
            Err(e) => vec![Failure::Open(e).answer(); self.calls.len()],
        }
    }

    /// Changes bit `bit` of the byte at `at` of the file.
    fn flip(&self, at: u64, bit: u32) {
        let mut file = std::fs::File::options()
            .read(true)
            .write(true)
            .open(&self.path)
            .unwrap();
        let mut byte = [0];
        file.seek(SeekFrom::Start(at)).unwrap();
        file.read_exact(&mut byte).unwrap();
        file.seek(SeekFrom::Start(at)).unwrap();
        file.write_all(&[byte[0] ^ (1 << bit)]).unwrap();
    }
}

/// Fails if the lists that a run reads from the drive, or from memory, are not compared: a run
/// over all of them then gives another number, or an error that names no section.
#[test]
fn a_changed_bit_in_the_lists_ends_a_run_from_memory_and_from_the_drive() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("one-changed-list");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let subject = subject(
        &dir,
        0,
        Family::Gnm {
            n: 5_000,
            m: 15_000,
        },
    );
    let call = everygraph_engine::operation("components", []).unwrap();
    let call = call.call([]).unwrap();
    let lists = |s: &&(String, Range<u64>)| s.0 == "adjacency.out.data";
    let bytes = &subject.sections.iter().find(lists).unwrap().1;
    // Among the lists of the nodes in the middle.
    let at = bytes.start.midpoint(bytes.end);
    let run = |way, mode| {
        let file = open(&subject.path).unwrap();
        answer(&file, &call, way, mode)
    };
    for mode in [ReadMode::Direct, ReadMode::Buffered] {
        for way in WAYS {
            run(way, mode).unwrap();
            subject.flip(at, 3);
            let damaged = run(way, mode).map_or_else(Failure::answer, Answer::Rows);
            let named = Answer::Damaged("adjacency.out.data".to_owned());
            assert_eq!(damaged, named, "{way:?}, {mode:?}");
            subject.flip(at, 3);
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Fails if one place of the reads gives the bytes of a block before the value of the block
/// was compared, or compares it with less than the block, and if one error of a read is
/// taken for something else than the damage of the file.
#[test]
fn an_operation_on_a_file_with_a_changed_bit_gives_the_same_or_names_the_damaged_section() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("one-changed-bit");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // The places in one graph.
    let places = tier().pick(1, 20, 60);
    let run = |i: usize, family: Family| -> BTreeSet<String> {
        let subject = subject(&dir, i, family.clone());
        let modes = [ReadMode::Direct, ReadMode::Buffered];
        let whole = modes.map(|mode| WAYS.map(|way| subject.answers(way, mode)));
        for answer in whole.iter().flatten().flatten() {
            assert!(
                !matches!(answer, Answer::Damaged(_)),
                "{family:?}: {answer:?}"
            );
        }
        let mut rng = SplitMix64::new(i as u64);
        let mut found = BTreeSet::new();
        for place in 0..places {
            let section = index(rng.below(subject.sections.len() as u64));
            let (name, bytes) = &subject.sections[section];
            let at = bytes.start + rng.below(bytes.end - bytes.start);
            let bit = rng.below_u32(8);
            subject.flip(at, bit);
            for (way, whole) in WAYS.iter().zip(&whole[place % 2]) {
                let answers = subject.answers(*way, modes[place % 2]);
                for ((call, answer), whole) in subject.calls.iter().zip(&answers).zip(whole) {
                    if answer == whole {
                        continue;
                    }
                    let case = || {
                        format!(
                            "{family:?}, bit {bit} of byte {at} ({name}), {:?} {way:?}",
                            (call.name(), call.parameters())
                        )
                    };
                    let Answer::Damaged(section) = answer else {
                        panic!("{}: {answer:.300?}, not {whole:.300?}", case());
                    };
                    assert_eq!(section, name, "{}", case());
                    found.insert(name.clone());
                }
            }
            subject.flip(at, bit);
        }
        assert!(
            subject.answers(WAYS[0], modes[0]) == whole[0][0],
            "the file was put back"
        );
        std::fs::remove_file(&subject.path).unwrap();
        found
    };
    let next = AtomicUsize::new(0);
    let families = families();
    let found: BTreeSet<String> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    let mut found = BTreeSet::new();
                    loop {
                        let i = next.fetch_add(1, Relaxed);
                        let Some(family) = families.get(i) else {
                            return found;
                        };
                        found.extend(run(i, family.clone()));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    std::fs::remove_dir(&dir).unwrap();
    // Enough places reach each part of a graph that an operation reads.
    for part in ["adjacency.out.", "adjacency.in.", "ids.", "results/"] {
        let reached = found.iter().any(|section| section.starts_with(part));
        assert!(reached || places < 20, "no damage of {part} in {found:?}");
    }
}
