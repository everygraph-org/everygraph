// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The map of a graph in its four phases: whatever stopped one before, it goes on from what the
//! graph's file keeps and writes the bytes of a map that nothing stopped; it says what its graph
//! weighs and where it comes from; and it stays in its budget, or names one in which it does. The
//! source of truth is the map file, read again and verified, and the graph's own rows.

use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use everygraph_core::{Budget, Memory, MemorySource, par};
use everygraph_engine::planner::{self, Change, Origin};
use everygraph_format::container::{Input, Provenance};
use everygraph_host::message::Warning;
use everygraph_host::phases::{
    Asked, Ended, Follow, Found, Halted, Made, Phase, Planned, Texts, Why, make,
};
use everygraph_ingest::build::{self, BuildOptions, Duplicates, GraphOptions, SelfLoops, Silent};
use everygraph_ingest::ids::MemoryScratch;
use everygraph_ingest::text::{Header, TextOptions, TextReader};
use everygraph_io::{FileSource, PAGES};
use everygraph_map::egmap::{MapReader, Metadata, NodeType, Weight};

/// A fresh directory of the test `test`.
fn directory(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("phases")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the graph file of the rows of `text`, with a column `amount` as its weight or none, as a
/// read of `pay.csv` does.
fn graph(path: &Path, text: &str, directed: bool) {
    let memory = Memory::unlimited();
    let read = TextOptions {
        header: Header::Present,
        weight: text.starts_with("a,b,amount").then(|| "amount".into()),
        ..TextOptions::default()
    };
    let options = GraphOptions {
        directed,
        self_loops: SelfLoops::Drop,
        duplicates: Duplicates::Events,
    };
    let reader = TextReader::open_within(MemorySource::new(text.as_bytes()), &read, &memory);
    let options = BuildOptions::new(options, NonZeroUsize::MIN);
    let sink = MemorySource::new(Vec::new());
    let built = build::build(
        &reader.unwrap(),
        &options,
        &memory,
        &MemoryScratch,
        sink,
        &Silent,
    );
    let about = Provenance {
        inputs: vec![Input {
            name: "pay.csv".into(),
            ..Input::default()
        }],
        ..Provenance::default()
    };
    let (sink, _) = built.unwrap().commit(about).unwrap();
    std::fs::write(path, sink.into_inner()).unwrap();
}

/// The rows of `groups` groups of `size` nodes: each node to `degree` others of its group and one of
/// the next, by a rule that needs no table of random numbers.
fn rows(groups: u32, size: u32, degree: u32, row: impl Fn(u32, u32) -> String) -> String {
    let mut text = String::new();
    for v in 0..groups * size {
        let (group, at) = (v / size, v % size);
        for i in 1..=degree {
            text += &row(v, group * size + (at + i * i + v % 3) % size);
        }
        text += &row(v, (v + size + v % 7) % (groups * size));
    }
    text
}

/// Follows a map: says what it was told, and stops at the start of a phase as a kill does.
#[derive(Default)]
struct Told {
    stop: Option<Phase>,
    dry: bool,
    ended: Mutex<Vec<(Found, bool)>>,
    warned: Mutex<Vec<&'static str>>,
    watch: Arc<par::Watch>,
}

impl Follow for Told {
    fn planned(&self, planned: &Planned<'_>) -> bool {
        assert_eq!(planned.plan.is_some(), planned.keeps.len() < 2);
        !self.dry
    }

    fn begins(&self, phase: Phase) {
        assert_ne!(self.stop, Some(phase), "stopped here");
    }

    fn ends(&self, found: Found, kept: bool) {
        self.ended.lock().unwrap().push((found, kept));
    }

    fn warns(&self, warning: &Warning) {
        self.warned.lock().unwrap().push(warning.code);
    }

    fn watch(&self) -> &Arc<par::Watch> {
        &self.watch
    }
}

fn asked<'a>(graph: &'a Path, out: &'a Path) -> Asked<'a> {
    Asked {
        graph,
        out,
        no_weight: false,
        again: false,
        memory: None,
        threads: NonZeroUsize::new(2).map(|two| (two, Origin::Argument)),
        texts: Texts::default(),
    }
}

/// The map that is `asked` for, in the budget that it says or a large one, and the most that its
/// ledger held.
fn run(asked: &Asked<'_>, told: &Told) -> (Result<Ended, Halted>, u64) {
    let budget = asked.memory.map_or(1 << 32, |(budget, _)| budget);
    let root = match planner::process_ledger(budget, PAGES) {
        Ok(root) => root,
        // The command refuses it by itself.
        Err(_) => Arc::new(Budget::new(budget)),
    };
    let machine = everygraph_host::machine(Some(asked.graph));
    let made = make(asked, (&root, &machine), told);
    assert!(root.peak() <= budget.max(1), "{} in {budget}", root.peak());
    (made, root.peak())
}

fn whole(asked: &Asked<'_>, told: &Told) -> Made {
    match run(asked, told).0 {
        Ok(Ended::Made(made)) => made,
        other => panic!("{other:?}"),
    }
}

/// The metadata of the map at `path`, once all of it is verified.
fn read(path: &Path) -> Metadata {
    let map = MapReader::open(FileSource::open(path).unwrap()).unwrap();
    map.verify(&Memory::unlimited()).unwrap();
    map.metadata().clone()
}

fn files(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).unwrap();
    let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// Graphs by what a pair of theirs counts, with that and their name.
fn graphs() -> Vec<(&'static str, String, bool, Weight)> {
    let plain = |u, v| format!("n{u},n{v}\n");
    let twice = |u, v| {
        if u % 5 == 0 {
            plain(u, v).repeat(2)
        } else {
            plain(u, v)
        }
    };
    let weighed = |u: u32, v: u32| format!("n{u},n{v},{}.5\n", (u + v) % 9 + 1);
    let both = |u: u32, v: u32| format!("n{u},n{v},{0}\nn{v},n{u},{0}\n", u % 4 + 1);
    let of = |head: &str, body: String| format!("{head}\n{body}");
    let sum = || Weight::Sum("amount".into());
    vec![
        (
            "pairs",
            of("a,b", rows(12, 30, 4, plain)),
            false,
            Weight::Pairs,
        ),
        (
            "repeated",
            of("a,b", rows(12, 30, 4, twice)),
            false,
            Weight::Events,
        ),
        (
            "weighted",
            of("a,b,amount", rows(12, 30, 4, weighed)),
            false,
            sum(),
        ),
        (
            "both ways",
            of("a,b,amount", rows(12, 30, 4, both)),
            true,
            sum(),
        ),
        ("one node", "a,b\nn1,n1\n".into(), false, Weight::Pairs),
        ("two nodes", "a,b\nn1,n2\n".into(), false, Weight::Pairs),
        (
            "no edge",
            "a,b\nn1,n1\nn2,n2\nn3,n3\n".into(),
            true,
            Weight::Pairs,
        ),
        ("no node", "a,b\n".into(), false, Weight::Pairs),
    ]
}

/// A map that was stopped before any phase, with the bytes of an unfinished write at the end of the
/// graph's file, goes on from the phases that ended, and is the map that nothing stopped. It says
/// what a pair counted. Then it is up to date; another name keeps the three phases.
///
/// It fails when a phase is kept under a key that leaves something out, when one runs again that is
/// kept, and when the weight in the metadata is not that of the groups.
#[test]
fn a_map_goes_on_from_the_phases_that_ended_and_is_the_same() {
    for (what, text, directed, weight) in graphs() {
        let dir = directory(&format!("goes on {what}"));
        let (first, out) = (dir.join("g.eg"), dir.join("g.egmap"));
        graph(&first, &text, directed);
        let clean = std::fs::read(&first).unwrap();
        let made = whole(&asked(&first, &out), &Told::default());
        assert_eq!(made.kept, [], "{what}");
        let expected = std::fs::read(&out).unwrap();
        assert_eq!(made.bytes, expected.len() as u64, "{what}");
        let says = read(&out);
        assert_eq!(says, made.metadata, "{what}");
        assert_eq!(says.source.weight, Some(weight), "{what}");
        let texts = [&says.name, &says.description, &says.attribution];
        assert_eq!(texts, ["g.eg", "", "pay.csv"], "{what}");
        assert_eq!(files(&dir), ["g.eg", "g.egmap"], "{what}");
        for (ended, phase) in Phase::ALL.into_iter().enumerate() {
            std::fs::remove_file(&out).unwrap();
            std::fs::write(&first, &clean).unwrap();
            let stopped = Told {
                stop: Some(phase),
                ..Told::default()
            };
            let killed = catch_unwind(AssertUnwindSafe(|| run(&asked(&first, &out), &stopped)));
            assert!(killed.is_err() && !out.exists(), "{what}: {phase:?}");
            let mut left = std::fs::read(&first).unwrap();
            left.extend([7; 5000]);
            std::fs::write(&first, left).unwrap();
            let told = Told::default();
            let made = whole(&asked(&first, &out), &told);
            assert_eq!(made.kept, Phase::ALL[..ended], "{what}: {phase:?}");
            let ends = told.ended.into_inner().unwrap();
            let kept = ends.iter().map(|(found, kept)| (found.phase(), *kept));
            let all = Phase::ALL
                .iter()
                .enumerate()
                .map(|(i, &phase)| (phase, i < ended));
            assert!(kept.eq(all), "{what}: {ends:?}");
            assert!(
                std::fs::read(&out).unwrap() == expected,
                "{what}: {phase:?}"
            );
        }
        let Ok(Ended::Current(there)) = run(&asked(&first, &out), &Told::default()).0 else {
            panic!("{what}: made again");
        };
        assert_eq!(there.metadata, says, "{what}");
        let named = Asked {
            texts: Texts {
                name: Some("Payments"),
                credit: Some("the bank"),
                ..Texts::default()
            },
            ..asked(&first, &out)
        };
        let renamed = whole(&named, &Told::default());
        assert_eq!(renamed.kept, Phase::ALL[..3], "{what}");
        // Without the texts, those of the map stay.
        let Ok(Ended::Current(there)) = run(&asked(&first, &out), &Told::default()).0 else {
            panic!("{what}: the texts of the map were lost");
        };
        let texts = [&there.metadata.name, &there.metadata.attribution];
        assert_eq!(texts, ["Payments", "the bank"], "{what}");
    }
}

/// A map finds its nodes by their names, and has the types of the graph with the nodes of each.
#[test]
fn a_map_has_the_names_and_the_types_of_the_nodes() {
    let dir = directory("names");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let rows = "person,ann,firm,acme\nperson,bob,firm,acme\nperson,bob,firm,ann\n";
    let head = "source_type,source,target_type,target";
    graph(&path, &format!("{head}\n{rows}"), false);
    let made = whole(&asked(&path, &out), &Told::default());
    let types = [("firm", 2), ("person", 2)].map(|(name, nodes)| NodeType {
        name: name.into(),
        nodes,
    });
    let mut has = made.metadata.node_types;
    has.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!((has, made.left_out), (types.to_vec(), vec![]));
    let map = MapReader::open(FileSource::open(&out).unwrap()).unwrap();
    let mut search = map.search().expect("a search of the nodes");
    for (text, nodes) in [("acme", 1), ("ann", 2), ("firm:ann", 1), ("eve", 0)] {
        let found = search.exact(text).unwrap();
        let count = found.iter().map(|places| places.end - places.start);
        assert_eq!(count.sum::<u64>(), nodes, "{text}");
    }
}

/// Without the weight each pair counts 1, and the map with it is another; a phase of one is not
/// taken for the other's.
#[test]
fn a_map_without_the_weight_has_phases_of_its_own() {
    let dir = directory("no weight");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let (_, text, directed, _) = graphs().swap_remove(2);
    graph(&path, &text, directed);
    let with = whole(&asked(&path, &out), &Told::default());
    let bare = Asked {
        no_weight: true,
        ..asked(&path, &out)
    };
    let without = whole(&bare, &Told::default());
    assert_eq!((with.kept, without.kept), (vec![], vec![]));
    assert_eq!(read(&out).source.weight, Some(Weight::Pairs));
    let again = Asked {
        again: true,
        ..asked(&path, &out)
    };
    assert_eq!(whole(&again, &Told::default()).kept, []);
    assert_eq!(whole(&bare, &Told::default()).kept, Phase::ALL[..3]);
}

/// From no budget at all, each refusal names a larger one, until the map is made, with the bytes of
/// one that had room; what it held stays below each. The phases that ended before a refusal are kept.
/// A dry run writes nothing.
#[test]
fn a_map_stays_in_its_budget_and_each_refusal_names_a_larger_one() {
    let dir = directory("budget");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let row = |u: u32, v: u32| format!("name-{u},name-{v},{}\n", u % 7 + 1);
    let mut text = "a,b,amount\n".to_owned();
    let _ = write!(text, "{}", rows(400, 100, 5, row));
    graph(&path, &text, true);
    let clean = std::fs::read(&path).unwrap();
    let dry = Told {
        dry: true,
        ..Told::default()
    };
    assert!(matches!(
        run(&asked(&path, &out), &dry).0,
        Ok(Ended::Planned)
    ));
    assert!(std::fs::read(&path).unwrap() == clean && !out.exists());
    whole(&asked(&path, &out), &Told::default());
    let expected = std::fs::read(&out).unwrap();
    let mut refused = Vec::new();
    for (before, phase) in Phase::ALL.into_iter().enumerate() {
        std::fs::remove_file(&out).unwrap();
        std::fs::write(&path, &clean).unwrap();
        let stopped = Told {
            stop: Some(phase),
            ..Told::default()
        };
        let ran = catch_unwind(AssertUnwindSafe(|| run(&asked(&path, &out), &stopped)));
        assert!(ran.is_err(), "{phase:?}");
        let (mut budget, mut kept, mut turns) = (1, before, 0);
        let made = loop {
            let within = Asked {
                memory: Some((budget, Origin::Argument)),
                ..asked(&path, &out)
            };
            let halted = match run(&within, &Told::default()).0 {
                Ok(Ended::Made(made)) => break made,
                Ok(other) => panic!("{other:?}"),
                Err(halted) => halted,
            };
            let had = halted.phase.is_none() || halted.kept.len() >= kept;
            assert!(!out.exists() && had, "{halted:?}");
            kept = kept.max(halted.kept.len());
            let named = named(&halted.why, budget);
            assert!(named > budget, "{named} after {budget}: {:?}", halted.why);
            refused.push((halted.phase, budget, named));
            (budget, turns) = (named, turns + 1);
            assert!(turns < 40, "{phase:?}: {refused:?}");
        };
        assert_eq!(made.kept.len(), kept, "{phase:?}");
        assert!(std::fs::read(&out).unwrap() == expected, "{phase:?}");
        assert_eq!(files(&dir), ["g.eg", "g.egmap"], "{phase:?}");
    }
    let phases = [None, Some(Phase::Tiles)];
    let all = phases
        .iter()
        .all(|phase| refused.iter().any(|(at, ..)| at == phase));
    assert!(all, "{refused:?}");
}

/// The least budget that a refusal in `budget` names.
fn named(why: &Why, budget: u64) -> u64 {
    match why {
        Why::Short(short) => {
            assert_eq!(short.budget, budget);
            short.needs
        }
        Why::Refused(refusal) => {
            let budget = refusal
                .ways_forward
                .iter()
                .find_map(|way| match way.change {
                    Change::Budget {
                        memory: Some(memory),
                        ..
                    } => way.needs_bytes.or(Some(memory)),
                    _ => None,
                });
            budget.expect("a budget that would do")
        }
        why => panic!("{why:?}"),
    }
}

/// A graph's file that cannot be written has a map too: it is not changed, nothing is left beside
/// the map, and the map does not point to results that the file has not.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_written_has_a_map_and_stays_as_it_is() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = directory("read-only");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let (_, text, directed, _) = graphs().swap_remove(0);
    graph(&path, &text, directed);
    let clean = std::fs::read(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
    if std::fs::File::options().append(true).open(&path).is_ok() {
        // As root, which no permission stops.
        return;
    }
    let told = Told::default();
    let made = whole(&asked(&path, &out), &told);
    assert_eq!(*told.warned.lock().unwrap(), ["read-only"]);
    assert!(made.kept.is_empty());
    assert!(std::fs::read(&path).unwrap() == clean);
    assert_eq!(files(&dir), ["g.eg", "g.egmap"]);
    let hierarchy = read(&out).source.hierarchy;
    assert!(
        format!("{hierarchy:?}").contains("key: None"),
        "{hierarchy:?}"
    );
    assert!(matches!(
        run(&asked(&path, &out), &Told::default()).0,
        Ok(Ended::Current(_))
    ));
}
