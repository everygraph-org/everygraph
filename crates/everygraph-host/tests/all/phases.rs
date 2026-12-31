// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The map of a graph in its four phases: whatever stopped one before, it goes on from what the
//! graph's file keeps and writes the bytes of a map that nothing stopped; it says what its graph
//! weighs and where it comes from; and it stays in its budget, or names one in which it does. The
//! source of truth is the map file, read again and verified, and the graph's own rows.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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

/// The rows of a graph of 20,000 nodes and so many edges, between any two (xorshift).
fn random(nodes: u64, edges: u32) -> String {
    let mut x = 1_u64;
    let mut node = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % nodes
    };
    (0..edges)
        .map(|_| format!("n{},n{}\n", node(), node()))
        .collect()
}

/// Follows a map: says what it was told, and stops at the start of a phase as a kill does.
#[derive(Default)]
struct Told<'a> {
    stop: Option<Phase>,
    dry: bool,
    /// Whether it stops once the tree is in the file, and what is counted in it is not.
    stops_at_counts: bool,
    /// What the test does as a phase begins.
    does: Option<&'a (dyn Fn(Phase) + Sync)>,
    ended: Mutex<Vec<(Found, bool)>>,
    warned: Mutex<Vec<&'static str>>,
    /// The phase that runs, and those that read the lists of the graph.
    at: Mutex<Option<Phase>>,
    read: Mutex<Vec<Phase>>,
    /// What the plan says that the graph's file grows by.
    grows: AtomicU64,
    /// The threads that the plan takes.
    threads: AtomicUsize,
    /// The times that a call began to read the graph.
    begun: AtomicUsize,
    watch: Arc<par::Watch>,
}

impl Follow for Told<'_> {
    fn planned(&self, planned: &Planned<'_>) -> bool {
        self.grows.store(planned.grows, Ordering::Relaxed);
        let threads = planned.plan.map_or(0, |plan| plan.threads().get());
        self.threads.store(threads, Ordering::Relaxed);
        assert_eq!(planned.plan.is_some(), planned.keeps.len() < 2);
        !self.dry
    }

    fn begins(&self, phase: Phase) {
        assert_ne!(self.stop, Some(phase), "stopped here");
        *self.at.lock().unwrap() = Some(phase);
        if let Some(does) = self.does {
            does(phase);
        }
    }

    fn writes(&self, now: bool) {
        assert!(now || !self.stops_at_counts, "stopped here");
    }

    fn reads(&self, _: &planner::Phase, _: u64) {
        self.begun.fetch_add(1, Ordering::Relaxed);
        let mut read = self.read.lock().unwrap();
        read.extend(*self.at.lock().unwrap());
        read.dedup();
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

/// The map that is `asked` for, in the budget that it says or a large one.
fn run(asked: &Asked<'_>, told: &Told<'_>) -> Result<Ended, Halted> {
    let budget = asked.memory.map_or(1 << 32, |(budget, _)| budget);
    let root = match planner::process_ledger(budget, PAGES) {
        Ok(root) => root,
        // The command refuses it by itself.
        Err(_) => Arc::new(Budget::new(budget)),
    };
    let machine = everygraph_host::machine(Some(asked.graph));
    let made = make(asked, (&root, &machine), told);
    assert!(root.peak() <= budget.max(1), "{} in {budget}", root.peak());
    made
}

fn whole(asked: &Asked<'_>, told: &Told<'_>) -> Made {
    match run(asked, told) {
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
        let Ok(Ended::Current(there)) = run(&asked(&first, &out), &Told::default()) else {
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
        let Ok(Ended::Current(there)) = run(&asked(&first, &out), &Told::default()) else {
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
    assert!(matches!(run(&asked(&path, &out), &dry), Ok(Ended::Planned)));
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
        let mut exact = BTreeSet::new();
        let made = loop {
            let within = Asked {
                memory: Some((budget, Origin::Argument)),
                ..asked(&path, &out)
            };
            let halted = match run(&within, &Told::default()) {
                Ok(Ended::Made(made)) => break made,
                Ok(other) => panic!("{other:?}"),
                Err(halted) => halted,
            };
            let had = halted.phase.is_none() || halted.kept.len() >= kept;
            assert!(!out.exists() && had, "{halted:?}");
            kept = kept.max(halted.kept.len());
            // The last two say the smallest that they work in, and do.
            let is_exact = matches!(&halted.why, Why::Short(short) if short.exact);
            let later = halted.phase >= Some(Phase::Layout);
            assert_eq!(is_exact, later, "{halted:?}");
            assert!(
                !later || exact.insert(halted.phase),
                "{refused:?} {halted:?}"
            );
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
        run(&asked(&path, &out), &Told::default()),
        Ok(Ended::Current(_))
    ));
}

/// A map of another graph, or of this one before it changed, is made again, though its texts are the
/// same and the graph's file keeps all phases; and what is made says which map it took the place of.
/// What says so of the rest is in `phases::keys`.
#[test]
fn a_map_of_another_graph_is_made_again() {
    let dir = directory("another");
    let (path, other) = (dir.join("g.eg"), dir.join("q.eg"));
    let (out, others) = (dir.join("g.egmap"), dir.join("q.egmap"));
    let (_, text, directed, _) = graphs().swap_remove(0);
    graph(&path, &text, directed);
    graph(&other, &format!("{text}n1,n2\nn1,n3\n"), directed);
    let made = whole(&asked(&path, &out), &Told::default());
    assert_eq!(made.replaced, None);
    let expected = std::fs::read(&out).unwrap();
    whole(&asked(&other, &others), &Told::default());
    std::fs::rename(&others, &out).unwrap();
    let made = whole(&asked(&path, &out), &Told::default());
    assert_eq!(made.replaced.as_deref(), Some("q.eg"));
    assert!(made.notes()[0].contains("\"q.eg\""), "{:?}", made.notes());
    assert!(std::fs::read(&out).unwrap() == expected);
}

/// Asked to run each phase again, it runs each: also the tree, which a map that was stopped leaves
/// without its counts, and which the next then takes as it is.
#[test]
fn a_phase_that_is_kept_runs_again_where_that_is_asked_for() {
    let dir = directory("again");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let (_, text, directed, _) = graphs().swap_remove(0);
    graph(&path, &text, directed);
    let read = |again| {
        let _ = std::fs::remove_file(&out);
        let told = Told::default();
        let asked = Asked {
            again,
            ..asked(&path, &out)
        };
        whole(&asked, &told);
        told.read.into_inner().unwrap()
    };
    let both = [Phase::Communities, Phase::Hierarchy];
    assert_eq!(read(false), both);
    assert_eq!(read(false), []);
    assert_eq!(read(true), both);
}

/// What a killed run left beside the map is gone before the work, and so is the unfinished map of a
/// run that ends. A second map at the same place is refused while the first runs, which does not see
/// it; and only its user reads what is unfinished.
#[test]
fn an_unfinished_map_is_of_one_run_and_is_not_left() {
    let dir = directory("one run");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let left = [
        "g.egmap.partial",
        "g.egmap.partial.eg",
        "g.egmap.partial.links",
    ];
    let (_, text, directed, _) = graphs().swap_remove(0);
    graph(&path, &text, directed);
    for name in left {
        std::fs::write(dir.join(name), "of a run that was killed").unwrap();
    }
    let does = |phase| {
        assert_eq!(files(&dir), ["g.eg", left[0]], "{phase:?}");
        let second = run(&asked(&path, &out), &Told::default()).unwrap_err();
        let Why::File(of, e) = second.why else {
            panic!("{second:?}")
        };
        assert_eq!((of, e.kind()), (out.clone(), ErrorKind::ResourceBusy));
        assert_eq!(second.kept, Phase::ALL[..phase as usize]);
    };
    let told = Told {
        does: Some(&does),
        ..Told::default()
    };
    whole(&asked(&path, &out), &told);
    assert_eq!(files(&dir), ["g.eg", "g.egmap"]);
    read(&out);
}

/// Who cannot read the graph cannot read its map, nor what the map is made in: those have the mode of
/// their user alone, and the map has that of the graph.
#[cfg(unix)]
#[test]
fn a_map_is_read_by_who_reads_its_graph() {
    use std::fs::File;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = directory("modes");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let row = |u: u32, v: u32| format!("name-{u},name-{v}\n");
    graph(&path, &format!("a,b\n{}", rows(400, 100, 5, row)), false);
    whole(&asked(&path, &out), &Told::default());
    let clean = std::fs::read(&path).unwrap();
    let mode = |path: &Path| Some(std::fs::metadata(path).ok()?.permissions().mode() & 0o777);
    // The last phase alone, in the least budget: the names and the links go through the scratch.
    let mut within = asked(&path, &out);
    let is_enough = |budget: &u64| {
        let _ = std::fs::remove_file(&out);
        let within = Asked {
            memory: Some((*budget, Origin::Argument)),
            ..within
        };
        run(&within, &Told::default()).is_ok()
    };
    let least = (17..)
        .map(|megabytes| megabytes * 1_000_000)
        .find(is_enough);
    within.memory = least.map(|budget| (budget, Origin::Argument));
    let unfinished = ["", ".eg", ".links"].map(|end| dir.join(format!("g.egmap.partial{end}")));
    let mut all = BTreeSet::new();
    for readers in [0o600, 0o640, 0o444, 0o400] {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&out);
        std::fs::write(&path, &clean).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(readers)).unwrap();
        let (ended, seen) = (
            std::sync::atomic::AtomicBool::new(false),
            Mutex::new(BTreeSet::new()),
        );
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !ended.load(Ordering::Relaxed) {
                    let modes = unfinished.iter().enumerate();
                    let modes = modes.filter_map(|(at, path)| Some((at, mode(path)?)));
                    seen.lock().unwrap().extend(modes);
                    std::thread::sleep(std::time::Duration::from_micros(200));
                }
            });
            let made = catch_unwind(AssertUnwindSafe(|| whole(&within, &Told::default())));
            ended.store(true, Ordering::Relaxed);
            made.unwrap();
        });
        assert_eq!(mode(&out), Some(readers));
        let mut seen = seen.into_inner().unwrap();
        // The map is whole for a moment before it takes its name.
        seen.remove(&(0, readers));
        assert!(seen.iter().all(|&(_, mode)| mode == 0o600), "{seen:?}");
        all.extend(seen.into_iter().map(|(at, _)| at));
    }
    // Root writes to every file, and so makes no copy.
    let is_root = File::options().append(true).open(&path).is_ok();
    assert_eq!(
        all,
        if is_root {
            [0, 2].into()
        } else {
            [0, 1, 2].into()
        }
    );
}

/// A map that did not end says which phases the file keeps: none, where it cannot be written.
#[cfg(unix)]
#[test]
fn a_map_that_did_not_end_says_what_the_file_keeps() {
    use std::fs::File;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = directory("not ended");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let (_, text, directed, _) = graphs().swap_remove(0);
    graph(&path, &text, directed);
    // The map cannot take the name of a directory that has a file.
    let does = |phase| {
        if phase == Phase::Tiles {
            std::fs::create_dir(&out).unwrap();
            std::fs::write(out.join("a"), "b").unwrap();
        }
    };
    let kept = |mode| {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        let told = Told {
            does: Some(&does),
            ..Told::default()
        };
        let halted = run(&asked(&path, &out), &told).unwrap_err();
        assert_eq!(halted.phase, Some(Phase::Tiles), "{halted:?}");
        std::fs::remove_dir_all(&out).unwrap();
        assert_eq!(files(&dir), ["g.eg"]);
        halted.kept
    };
    if File::options().append(true).open(&path).is_ok() {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        let is_root = File::options().append(true).open(&path).is_ok();
        assert!(is_root || kept(0o444).is_empty());
    }
    assert_eq!(kept(0o644), Phase::ALL[..3]);
}

/// A map in `budget` on `threads` threads.
fn within<'a>((graph, out): (&'a Path, &'a Path), budget: u64, threads: usize) -> Asked<'a> {
    Asked {
        memory: Some((budget, Origin::Argument)),
        threads: NonZeroUsize::new(threads).map(|threads| (threads, Origin::Argument)),
        ..asked(graph, out)
    }
}

/// Whether a map that is `asked` for comes to where `told` stops it.
fn comes_to(asked: &Asked<'_>, told: &Told<'_>) -> bool {
    catch_unwind(AssertUnwindSafe(|| run(asked, told))).is_err()
}

/// The least budget below a gigabyte that `does`, or a little more.
fn least(does: impl Fn(u64) -> bool) -> u64 {
    let (mut no, mut yes) = (1, 1 << 30);
    while yes - no > 50_000 {
        let middle = u64::midpoint(no, yes);
        *(if does(middle) { &mut yes } else { &mut no }) = middle;
    }
    yes
}

/// What is counted in the tree has no plan: in a budget that is enough on one thread it ends on
/// however many were asked for.
#[test]
fn a_count_falls_to_the_threads_that_fit() {
    let dir = directory("count");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    // Without any structure: its groups have the most links.
    let text = format!("a,b\n{}", random(20_000, 100_000));
    graph(&path, &text, false);
    let counts = Told {
        stops_at_counts: true,
        ..Told::default()
    };
    assert!(comes_to(&asked(&path, &out), &counts));
    let file = std::fs::read(&path).unwrap();
    let ends = |budget, threads| {
        std::fs::write(&path, &file).unwrap();
        // The layout is not of this test.
        let counted = Told {
            stop: Some(Phase::Layout),
            ..Told::default()
        };
        comes_to(&within((&path, &out), budget, threads), &counted)
    };
    let budget = least(|budget| ends(budget, 1));
    for threads in [2, 16] {
        assert!(ends(budget, threads), "{threads} threads in {budget}");
    }
}

/// The tree is planned as the communities are. Of a graph that is large enough it holds more, and
/// where the plan takes one more thread nothing is left for that: it starts again on fewer.
#[test]
fn a_tree_falls_to_the_threads_that_fit() {
    let dir = directory("tree");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let text = format!("a,b\n{}", random(200_000, 1_000_000));
    graph(&path, &text, false);
    let found = Told {
        stop: Some(Phase::Hierarchy),
        ..Told::default()
    };
    assert!(comes_to(&asked(&path, &out), &found));
    let file = std::fs::read(&path).unwrap();
    let two = least(|budget| {
        let dry = Told {
            dry: true,
            ..Told::default()
        };
        let planned = run(&within((&path, &out), budget, 16), &dry).is_ok();
        planned && dry.threads.into_inner() > 1
    });
    let begun = [two, 1 << 30].map(|budget| {
        std::fs::write(&path, &file).unwrap();
        let made = Told {
            stops_at_counts: true,
            ..Told::default()
        };
        assert!(comes_to(&within((&path, &out), budget, 16), &made));
        made.begun.into_inner()
    });
    assert!(begun[0] > begun[1], "{begun:?} in {two}");
}

/// The graph's file does not grow by more than the plan says, also for a graph without any structure,
/// whose groups have links to all others; and by nothing once it keeps the phases.
#[test]
fn a_plan_says_the_most_that_the_file_grows_by() {
    let dir = directory("grows");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let path_of: String = (0..20_000).map(|v| format!("n{v},n{}\n", v + 1)).collect();
    let pairs: String = (0..20_000)
        .map(|v| format!("n{},n{}\n", 2 * v, 2 * v + 1))
        .collect();
    for (what, rows) in [
        ("sparse", random(20_000, 30_000)),
        ("random", random(20_000, 100_000)),
        ("path", path_of),
        ("pairs", pairs),
        ("small", "n1,n2\n".into()),
    ] {
        for directed in [false, true] {
            graph(&path, &format!("a,b\n{rows}"), directed);
            let _ = std::fs::remove_file(&out);
            let before = std::fs::metadata(&path).unwrap().len();
            for keeps in [false, true] {
                let told = Told::default();
                let asked = Asked {
                    again: false,
                    texts: Texts {
                        name: keeps.then_some("Another"),
                        ..Texts::default()
                    },
                    ..asked(&path, &out)
                };
                whole(&asked, &told);
                let grew = std::fs::metadata(&path).unwrap().len() - before;
                let said = told.grows.into_inner();
                assert!(keeps || grew <= said, "{what}: {grew} of {said}");
                assert!(!keeps || said == 0, "{what}: {said}");
            }
        }
    }
}

/// A disk that may be too small is told before the work that fills it, and again for the scratch of
/// the last phase, which is known then; and one that fills leaves nothing of the map on it.
#[cfg(target_os = "linux")]
#[test]
fn a_disk_that_may_be_too_small_is_told_before_it_is_full() {
    const TEST: &str = "phases::a_disk_that_may_be_too_small_is_told_before_it_is_full";
    let Some(disk) = everygraph_oracle::scratch::small_disk(env!("CARGO_TARGET_TMPDIR"), TEST)
    else {
        return;
    };
    let dir = directory("disk");
    let (path, out) = (dir.join("g.eg"), dir.join("g.egmap"));
    let row = |u: u32, v: u32| format!("name-{u},name-{v}\n");
    graph(&path, &format!("a,b\n{}", rows(400, 100, 5, row)), false);
    whole(&asked(&path, &out), &Told::default());
    // The graph has room, and the map goes to the small disk, in the least budget that has scratch.
    let there = disk.path().join("g.egmap");
    let mut budgets = (17..).map(|megabytes| megabytes * 1_000_000);
    let (told, halted) = budgets
        .find_map(|budget| {
            let told = Told::default();
            let within = Asked {
                memory: Some((budget, Origin::Argument)),
                ..asked(&path, &there)
            };
            let halted = run(&within, &told).unwrap_err();
            (!matches!(halted.why, Why::Short(_) | Why::Refused(_))).then_some((told, halted))
        })
        .unwrap();
    assert!(matches!(halted.why, Why::Full(_)), "{halted:?}");
    assert_eq!(*told.warned.lock().unwrap(), ["low-disk"]);
    assert_eq!(files(disk.path()), [""; 0]);
    // A graph on it: its file has no room to grow.
    let there = disk.path().join("p.eg");
    graph(&there, "a,b\nn1,n2\n", false);
    let told = Told::default();
    whole(&asked(&there, &there.with_extension("egmap")), &told);
    assert_eq!(*told.warned.lock().unwrap(), ["low-disk"]);
}
