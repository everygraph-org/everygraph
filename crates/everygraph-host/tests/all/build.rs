// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The input of a build, opened and sampled in its budget ([`opening`]), which is of no
//! use to a caller unless every text fits it, and its plain copy, made in the budget of the
//! build. The source of truth is the ledger.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, Memory};
use everygraph_engine::planner::{Origin, Request};
use everygraph_host::build::{Prepared, opening, plan, prepare};
use everygraph_ingest::build::{Duplicates, SelfLoops, Silent};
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
    let (loops, duplicates) = (SelfLoops::Drop, Duplicates::Events);
    prepare(path, text, None, loops, duplicates, memory).unwrap()
}

/// The least [`opening`] holds the samples of the texts that take the most: blocks of the
/// shortest rows, whose identifiers it keeps, and a header and rows of the longest line.
#[test]
fn the_least_opening_holds_the_sample_of_any_text() {
    let wide = {
        let name = "n".repeat((1 << 19) - 8);
        let names = format!("source,target,{name}\n");
        names + &format!("1,2,{name}\n").repeat(24)
    };
    let short = "1 2\n".repeat(3 << 20);
    let many_names = "a,".repeat(1 << 18) + "b\n" + &("1,".repeat(1 << 18) + "2\n").repeat(24);
    for (name, text) in [("short", &short), ("wide", &wide), ("names", &many_names)] {
        let ledger = Arc::new(Budget::new(opening(0)));
        let memory = Memory::from(Arc::clone(&ledger));
        let input = prepared(
            &file(name, text.as_bytes()),
            &TextOptions::default(),
            &memory,
        );
        let (sample, exact) = input
            .sample(&memory)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!exact && sample.rows > 0, "{name}");
    }
}

/// A zstd frame that holds `text` in one block of the bytes as they are (RFC 8878, § 3.1.1).
fn zstd(text: &str) -> Vec<u8> {
    let last = 1;
    let block = u32::try_from(text.len()).unwrap() << 3 | last;
    let magic = [0x28, 0xb5, 0x2f, 0xfd, 0, 7 << 3];
    [&magic, &block.to_le_bytes()[..3], text.as_bytes()].concat()
}

/// The names of a header are in the ledger from the opening to the end of the plain copy:
/// in the budget of the opening, then in the one admitted, and nobody else's in between
/// (`NotAdmitted::held` is what others hold); the plain copy, where the scratch is held in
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
        let (sample, _) = input.sample(&memory).unwrap();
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
        assert_eq!((refused.unwrap_err().held, ledger.used()), (0, 0));

        let mut input = prepared(&path, &text, &memory);
        let process = Arc::new(Budget::new(1 << 30));
        let admitted = input.admit(&plan(256 << 20), &process).unwrap();
        assert_eq!((admitted.held, ledger.used()), (0, 0));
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
