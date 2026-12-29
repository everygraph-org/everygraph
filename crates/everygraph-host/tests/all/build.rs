// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The input of a build, opened and sampled in its budget ([`opening`]), which is of no
//! use to a caller unless every text fits it, and its plain copy, made in the budget of the
//! build. The source of truth is the ledger.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemoryKind, Pages, Rounding};
use everygraph_engine::planner::{Origin, Request, process_ledger};
use everygraph_host::build::{Asked, Prepared, opening, plan, prepare};
use everygraph_ingest::build::{Silent, needs};
use everygraph_ingest::native::Job;
use everygraph_ingest::text::{Header, TextOptions};

/// `text` in a file of its own.
fn file(name: &str, text: &[u8]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("build");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn prepared(path: &Path, text: &TextOptions, memory: &Memory) -> Prepared {
    let asked = Asked {
        path: path.to_owned(),
        text: text.clone(),
        ..Asked::default()
    };
    prepare(&asked, memory).unwrap()
}

/// The least that an input is opened in, whatever its budget, holds the samples of the texts that
/// take the most: blocks of the shortest rows, whose identifiers it keeps, and a header and rows
/// of the longest line. The plan counts all of it: each is opened and sampled again in what its
/// first stage has, and takes no more.
#[test]
fn the_least_opening_holds_the_sample_of_any_text() {
    let wide = {
        let name = "n".repeat((1 << 19) - 8);
        let names = format!("source,target,{name}\n");
        names + &format!("1,2,{name}\n").repeat(24)
    };
    let short = "1 2\n".repeat(3 << 20);
    let many_names = "a,".repeat(1 << 18) + "b\n" + &("1,".repeat(1 << 18) + "2\n").repeat(24);
    for (name, text) in [
        ("short", short.as_bytes()),
        ("wide", wide.as_bytes()),
        ("names", many_names.as_bytes()),
        ("compressed", &zstd(&wide)),
    ] {
        let path = file(name, text);
        let opened = |budget| {
            let ledger = Arc::new(Budget::new(budget));
            let memory = Memory::from(Arc::clone(&ledger));
            let input = prepared(&path, &TextOptions::default(), &memory);
            let sampled = input.sample(&memory, &Silent);
            let (sample, exact) = sampled.unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!exact && sample.rows > 0, "{name}");
            let options = input.options(NonZeroUsize::MIN);
            let stages = needs(&sample, &options, 0, Rounding::NONE).stages;
            let first = stages[0].needs.iter().map(|need| need.least).sum::<u64>();
            (ledger.limit(), first)
        };
        let (least, first) = opened(opening(0));
        assert_eq!(least, 32 << 20, "{name}");
        // With what the process holds beside it.
        let budget = first + (16 << 20);
        assert_eq!(opened(opening(budget)), (first, first), "{name}");
    }
}

/// A zstd frame that holds `text` in blocks of the bytes as they are (RFC 8878, § 3.1.1).
fn zstd(text: &str) -> Vec<u8> {
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 7 << 3];
    let mut blocks = text.as_bytes().chunks(128 << 10).peekable();
    while let Some(bytes) = blocks.next() {
        let last = u32::from(blocks.peek().is_none());
        let block = u32::try_from(bytes.len()).unwrap() << 3 | last;
        frame.extend_from_slice(&block.to_le_bytes()[..3]);
        frame.extend_from_slice(bytes);
    }
    frame
}

/// The names of a header are in the ledger from the opening to the end of the plain copy:
/// in the budget of the opening, then in the one admitted, and in none in between, so that no
/// refusal takes them for what others hold; the plain copy, where the scratch is held in
/// memory, is there too, with its sample.
#[test]
fn a_compressed_input_holds_its_header_and_its_copy_in_the_budget_admitted() {
    let text = TextOptions {
        header: Header::Present,
        ..TextOptions::default()
    };
    let plain = format!("a,b,{}\n1,2,3\n", "n".repeat(10_000));
    let path = file("copy", &zstd(&plain));
    let roots = [
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        Path::new("/dev/shm"),
    ];
    for root in roots.into_iter().filter(|root| root.is_dir()) {
        let ledger = Arc::new(Budget::new(opening(0)));
        let memory = Memory::from(Arc::clone(&ledger));
        let mut input = prepared(&path, &text, &memory);
        assert!(input.compressed() && ledger.used() > 10_000);
        let (sample, _) = input.sample(&memory, &Silent).unwrap();
        let options = input.options(NonZeroUsize::MIN);
        let machine = everygraph_host::machine(None);
        let plan = |budget| {
            let request = Request {
                memory: Some((budget, Origin::Argument)),
                threads: Some((NonZeroUsize::MIN, Origin::Argument)),
                ..Request::default()
            };
            plan(sample, options, &machine, &request).unwrap()
        };
        let refused = input.admit(&plan(1 << 20), &ledger);
        assert!(refused.is_err() && ledger.used() == 0);

        let mut input = prepared(&path, &text, &memory);
        let process = Arc::new(Budget::new(1 << 30));
        let admitted = input.admit(&plan(256 << 20), &process).unwrap();
        assert_eq!(ledger.used(), 0);
        let held = admitted.budget.used();
        assert!(held > 10_000, "{held}");
        let spec = input.spec(format!("{}/copy.eg", root.display()));
        let job = Job::open(root, &spec, &Silent).unwrap();
        let copied = input.copied(&job, &admitted, &memory, &Silent).unwrap();
        assert!(!input.compressed() && copied.rows == 1);
        let in_memory = everygraph_io::memory_backed(root);
        let copy = if in_memory { plain.len() as u64 } else { 0 };
        let names = input.reader.holds().header;
        assert!(names > 10_000);
        assert_eq!(admitted.budget.used(), names + copy);
        assert_eq!(input.reader.holds().scratch, in_memory.then_some(copy));
        input.reader.release();
        assert_eq!(admitted.budget.used(), 0);
        assert!(job.fail(false).scratch.is_none());
    }
}

/// The sample of the plain copy takes the room that the claim of the build holds for its
/// threads, none of which works yet, in a process whose budget is the build's: a copy held in
/// memory whose sample fits only there is kept.
#[test]
#[expect(clippy::print_stderr, reason = "a skipped test says so")]
fn the_sample_of_a_plain_copy_takes_the_room_of_the_threads() {
    let root = Path::new("/dev/shm");
    if !everygraph_io::memory_backed(root) {
        eprintln!("skipped: /dev/shm is not a file system held in memory");
        return;
    }
    let plain: String = (0..1_000_000).map(|i| format!("{i} {}\n", i + 1)).collect();
    let path = file("room", &zstd(&plain));
    let sampled = {
        let ledger = Arc::new(Budget::new(opening(0)));
        let memory = Memory::from(Arc::clone(&ledger));
        let input = prepared(
            &file("plain", plain.as_bytes()),
            &TextOptions::default(),
            &memory,
        );
        input.sample(&memory, &Silent).unwrap();
        ledger.peak()
    };
    let memory = Memory::from(Arc::new(Budget::new(opening(0))));
    let mut input = prepared(&path, &TextOptions::default(), &memory);
    let (sample, _) = input.sample(&memory, &Silent).unwrap();
    let request = Request {
        memory: Some((256 << 20, Origin::Argument)),
        threads: Some((NonZeroUsize::MIN, Origin::Argument)),
        ..Request::default()
    };
    let options = input.options(NonZeroUsize::MIN);
    let plan = plan(sample, options, &everygraph_host::machine(None), &request).unwrap();
    let process = process_ledger(256 << 20, Pages::HEAP).unwrap();
    let admitted = input.admit(&plan, &process).unwrap();
    let job = Job::open(
        root,
        &input.spec(format!("{}/room.eg", root.display())),
        &Silent,
    )
    .unwrap();
    // Beside the copy, what is left is short of the sample by half of what the claim has for
    // one thread.
    let budget = Memory::from(Arc::clone(&admitted.budget));
    let others = budget.available() - plain.len() as u64 - sampled + (1 << 20);
    let _others = budget
        .reserve("others", MemoryKind::Anonymous, others)
        .unwrap();
    let copied = input.copied(&job, &admitted, &memory, &Silent).unwrap();
    assert!(!input.compressed(), "the copy was given back");
    assert!(copied.rows > 0);
    assert!(job.fail(false).scratch.is_none());
}
